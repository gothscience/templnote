using Microsoft.Data.Sqlite;

namespace Templnote.Store;

public enum IndexedItemKind
{
    Folder,
    Note,
    Text,
    Media,
    Other
}

public sealed record IndexedItemMeta(
    long Id,
    IndexedItemKind Kind,
    string Path,
    string RelativePath,
    string Name,
    string ParentFolder,
    string Extension,
    long SizeBytes,
    long MtimeTicks);

public sealed record TrigramBlockHit(
    long ItemId,
    string Kind,
    string Path,
    string BlockId,
    string Title,
    string Body);

/// <summary>
/// Derived SQLite (WAL + FTS5 trigram + BM25) search database for Templnote.
/// </summary>
public sealed partial class SearchDatabase : IDisposable
{
    private readonly object _gate = new();
    private readonly SqliteConnection _conn;
    private bool _disposed;

    public string DbPath { get; }

    public SearchDatabase(string dbPath)
    {
        DbPath = dbPath;
        var dir = Path.GetDirectoryName(dbPath);
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);

        _conn = new SqliteConnection($"Data Source={dbPath};Pooling=False");
        _conn.Open();
        ConfigureAndMigrate();
    }

    private void ConfigureAndMigrate()
    {
        using var cmd = _conn.CreateCommand();
        cmd.CommandText = """
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE COLLATE NOCASE,
                rel_path TEXT NOT NULL,
                name TEXT NOT NULL,
                parent_folder TEXT NOT NULL,
                ext TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                mtime_ticks INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_items_kind_updated ON items(kind, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_items_parent_name ON items(parent_folder, name);
            CREATE INDEX IF NOT EXISTS idx_items_name ON items(name);

            CREATE TABLE IF NOT EXISTS blocks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
                block_id TEXT NOT NULL,
                body TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_blocks_item ON blocks(item_id);

            CREATE VIRTUAL TABLE IF NOT EXISTS search_trigram USING fts5(
                item_id UNINDEXED,
                kind UNINDEXED,
                path UNINDEXED,
                block_id UNINDEXED,
                title,
                body,
                tokenize = 'trigram'
            );

            CREATE TABLE IF NOT EXISTS databases (
                id TEXT PRIMARY KEY,
                folder_path TEXT NOT NULL UNIQUE COLLATE NOCASE,
                title TEXT NOT NULL,
                schema_json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS db_properties (
                database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
                prop_id TEXT NOT NULL,
                name TEXT NOT NULL,
                type TEXT NOT NULL,
                config_json TEXT NOT NULL,
                position INTEGER NOT NULL,
                PRIMARY KEY (database_id, prop_id)
            );

            CREATE TABLE IF NOT EXISTS db_rows (
                doc_path TEXT PRIMARY KEY COLLATE NOCASE,
                database_id TEXT NOT NULL REFERENCES databases(id) ON DELETE CASCADE,
                title TEXT NOT NULL,
                props_json TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_db_rows_db ON db_rows(database_id, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_db_rows_title ON db_rows(database_id, title COLLATE NOCASE);

            CREATE TABLE IF NOT EXISTS db_relations (
                source_doc TEXT NOT NULL COLLATE NOCASE,
                prop_id TEXT NOT NULL,
                target_doc TEXT NOT NULL COLLATE NOCASE,
                PRIMARY KEY (source_doc, prop_id, target_doc)
            );

            CREATE INDEX IF NOT EXISTS idx_db_relations_target ON db_relations(target_doc, prop_id);
            """;
        cmd.ExecuteNonQuery();

        // Additive migration: older vault indexes predate stable row ids.
        EnsureColumn("db_rows", "row_id", "TEXT");
        using (var indexCmd = _conn.CreateCommand())
        {
            indexCmd.CommandText = """
                CREATE UNIQUE INDEX IF NOT EXISTS idx_db_rows_row_id
                ON db_rows(row_id) WHERE row_id IS NOT NULL;
                """;
            indexCmd.ExecuteNonQuery();
        }
    }

    private void EnsureColumn(string table, string column, string type)
    {
        using (var info = _conn.CreateCommand())
        {
            info.CommandText = $"PRAGMA table_info({table});";
            using var reader = info.ExecuteReader();
            while (reader.Read())
            {
                if (string.Equals(reader.GetString(1), column, StringComparison.OrdinalIgnoreCase))
                    return;
            }
        }

        using var alter = _conn.CreateCommand();
        alter.CommandText = $"ALTER TABLE {table} ADD COLUMN {column} {type};";
        alter.ExecuteNonQuery();
    }

    public int GetBlockCount()
    {
        lock (_gate)
        {
            if (_disposed) return 0;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = "SELECT COUNT(*) FROM blocks;";
            return Convert.ToInt32(cmd.ExecuteScalar());
        }
    }

    public int GetBlockCountForPath(string path)
    {
        lock (_gate)
        {
            if (_disposed) return 0;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = """
                SELECT COUNT(*) FROM blocks b
                JOIN items i ON i.id = b.item_id
                WHERE i.path = $path COLLATE NOCASE;
                """;
            cmd.Parameters.AddWithValue("$path", path);
            return Convert.ToInt32(cmd.ExecuteScalar());
        }
    }

    public Dictionary<string, IndexedItemMeta> LoadAllItems()
    {
        lock (_gate)
        {
            var map = new Dictionary<string, IndexedItemMeta>(StringComparer.OrdinalIgnoreCase);
            if (_disposed) return map;

            using var cmd = _conn.CreateCommand();
            cmd.CommandText = "SELECT id, kind, path, rel_path, name, parent_folder, ext, size_bytes, mtime_ticks FROM items;";
            using var reader = cmd.ExecuteReader();
            while (reader.Read())
            {
                var meta = new IndexedItemMeta(
                    reader.GetInt64(0),
                    ParseKind(reader.GetString(1)),
                    reader.GetString(2),
                    reader.GetString(3),
                    reader.GetString(4),
                    reader.GetString(5),
                    reader.GetString(6),
                    reader.GetInt64(7),
                    reader.GetInt64(8));
                map[meta.Path] = meta;
            }
            return map;
        }
    }

    public void ApplyBatch(
        IReadOnlyList<(IndexedItemMeta Meta, IReadOnlyList<(string BlockId, string Body)> Blocks)> upserts,
        IReadOnlyList<string> deletePaths)
    {
        if (upserts.Count == 0 && deletePaths.Count == 0) return;

        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();

            foreach (var path in deletePaths)
            {
                DeleteItemInternal(path, tx);
            }

            foreach (var (meta, blocks) in upserts)
            {
                var itemId = UpsertItemInternal(meta, tx);
                ReplaceBlocksInternal(itemId, meta, blocks, tx);
            }

            tx.Commit();
        }
    }

    public void UpsertSingleBlock(IndexedItemMeta meta, string blockId, string body)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();
            var itemId = UpsertItemInternal(meta, tx);
            DeleteItemBlocksInternal(itemId, blockId, tx);
            InsertBlocksInternal(itemId, meta, [(blockId, body)], tx);
            tx.Commit();
        }
    }

    public void RemoveByPath(string path)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();
            DeleteItemInternal(path, tx);
            tx.Commit();
        }
    }

    public List<TrigramBlockHit> QueryTrigram(IReadOnlyList<string> trigramTerms, int limit = 200)
    {
        var results = new List<TrigramBlockHit>();
        if (trigramTerms.Count == 0) return results;

        var ftsQuery = string.Join(" AND ", trigramTerms.Select(t => $"\"{t.Replace("\"", "\"\"")}\""));

        lock (_gate)
        {
            if (_disposed) return results;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = """
                SELECT item_id, kind, path, block_id, title, body
                FROM search_trigram
                WHERE search_trigram MATCH $q
                LIMIT $lim;
                """;
            cmd.Parameters.AddWithValue("$q", ftsQuery);
            cmd.Parameters.AddWithValue("$lim", limit);

            using var reader = cmd.ExecuteReader();
            while (reader.Read())
            {
                results.Add(new TrigramBlockHit(
                    reader.GetInt64(0),
                    reader.GetString(1),
                    reader.GetString(2),
                    reader.GetString(3),
                    reader.GetString(4),
                    reader.GetString(5)));
            }
        }
        return results;
    }

    private long UpsertItemInternal(IndexedItemMeta meta, SqliteTransaction tx)
    {
        using var cmd = _conn.CreateCommand();
        cmd.Transaction = tx;
        cmd.CommandText = """
            INSERT INTO items (kind, path, rel_path, name, parent_folder, ext, size_bytes, mtime_ticks, updated_at)
            VALUES ($kind, $path, $rel, $name, $parent, $ext, $size, $mtime, $updated)
            ON CONFLICT(path) DO UPDATE SET
                kind = excluded.kind,
                rel_path = excluded.rel_path,
                name = excluded.name,
                parent_folder = excluded.parent_folder,
                ext = excluded.ext,
                size_bytes = excluded.size_bytes,
                mtime_ticks = excluded.mtime_ticks,
                updated_at = excluded.updated_at
            RETURNING id;
            """;
        cmd.Parameters.AddWithValue("$kind", KindToString(meta.Kind));
        cmd.Parameters.AddWithValue("$path", meta.Path);
        cmd.Parameters.AddWithValue("$rel", meta.RelativePath);
        cmd.Parameters.AddWithValue("$name", meta.Name);
        cmd.Parameters.AddWithValue("$parent", meta.ParentFolder);
        cmd.Parameters.AddWithValue("$ext", meta.Extension);
        cmd.Parameters.AddWithValue("$size", meta.SizeBytes);
        cmd.Parameters.AddWithValue("$mtime", meta.MtimeTicks);
        cmd.Parameters.AddWithValue("$updated", DateTimeOffset.UtcNow.ToUnixTimeMilliseconds());
        return Convert.ToInt64(cmd.ExecuteScalar());
    }

    private void DeleteItemBlocksInternal(long itemId, string? blockId, SqliteTransaction tx)
    {
        var filter = blockId is null ? string.Empty : " AND block_id = $bid";
        foreach (var table in new[] { "blocks", "search_trigram" })
        {
            using var del = _conn.CreateCommand();
            del.Transaction = tx;
            del.CommandText = $"DELETE FROM {table} WHERE item_id = $id{filter};";
            del.Parameters.AddWithValue("$id", itemId);
            if (blockId is not null)
                del.Parameters.AddWithValue("$bid", blockId);
            del.ExecuteNonQuery();
        }
    }

    private void ReplaceBlocksInternal(
        long itemId,
        IndexedItemMeta meta,
        IReadOnlyList<(string BlockId, string Body)> blocks,
        SqliteTransaction tx)
    {
        DeleteItemBlocksInternal(itemId, null, tx);
        InsertBlocksInternal(itemId, meta, blocks, tx);
    }

    private void InsertBlocksInternal(
        long itemId,
        IndexedItemMeta meta,
        IReadOnlyList<(string BlockId, string Body)> blocks,
        SqliteTransaction tx)
    {
        if (blocks.Count == 0) return;
        var kindStr = KindToString(meta.Kind);

        using var ins = _conn.CreateCommand();
        ins.Transaction = tx;
        ins.CommandText = "INSERT INTO blocks (item_id, block_id, body) VALUES ($id, $bid, $body);";
        var pInsId = ins.Parameters.Add("$id", SqliteType.Integer);
        var pInsBid = ins.Parameters.Add("$bid", SqliteType.Text);
        var pInsBody = ins.Parameters.Add("$body", SqliteType.Text);
        pInsId.Value = itemId;

        using var insTri = _conn.CreateCommand();
        insTri.Transaction = tx;
        insTri.CommandText = """
            INSERT INTO search_trigram (item_id, kind, path, block_id, title, body)
            VALUES ($id, $kind, $path, $bid, $title, $body);
            """;
        var pTriId = insTri.Parameters.Add("$id", SqliteType.Integer);
        var pTriKind = insTri.Parameters.Add("$kind", SqliteType.Text);
        var pTriPath = insTri.Parameters.Add("$path", SqliteType.Text);
        var pTriBid = insTri.Parameters.Add("$bid", SqliteType.Text);
        var pTriTitle = insTri.Parameters.Add("$title", SqliteType.Text);
        var pTriBody = insTri.Parameters.Add("$body", SqliteType.Text);
        pTriId.Value = itemId;
        pTriKind.Value = kindStr;
        pTriPath.Value = meta.Path;
        pTriTitle.Value = meta.Name;

        foreach (var (blockId, body) in blocks)
        {
            pInsBid.Value = blockId;
            pInsBody.Value = body;
            ins.ExecuteNonQuery();

            pTriBid.Value = blockId;
            pTriBody.Value = body;
            insTri.ExecuteNonQuery();
        }
    }

    private void DeleteItemInternal(string path, SqliteTransaction tx)
    {
        long? itemId = null;
        using (var find = _conn.CreateCommand())
        {
            find.Transaction = tx;
            find.CommandText = "SELECT id FROM items WHERE path = $path;";
            find.Parameters.AddWithValue("$path", path);
            var scalar = find.ExecuteScalar();
            if (scalar is not null && scalar != DBNull.Value)
                itemId = Convert.ToInt64(scalar);
        }

        if (itemId is null) return;

        using (var delTri = _conn.CreateCommand())
        {
            delTri.Transaction = tx;
            delTri.CommandText = "DELETE FROM search_trigram WHERE item_id = $id;";
            delTri.Parameters.AddWithValue("$id", itemId.Value);
            delTri.ExecuteNonQuery();
        }

        using (var delItem = _conn.CreateCommand())
        {
            delItem.Transaction = tx;
            delItem.CommandText = "DELETE FROM items WHERE id = $id;";
            delItem.Parameters.AddWithValue("$id", itemId.Value);
            delItem.ExecuteNonQuery();
        }
    }

    public static string KindToString(IndexedItemKind kind) => kind switch
    {
        IndexedItemKind.Folder => "folder",
        IndexedItemKind.Note => "note",
        IndexedItemKind.Text => "text",
        IndexedItemKind.Media => "media",
        _ => "other"
    };

    public static IndexedItemKind ParseKind(string kind) => kind switch
    {
        "folder" => IndexedItemKind.Folder,
        "note" => IndexedItemKind.Note,
        "text" => IndexedItemKind.Text,
        "media" => IndexedItemKind.Media,
        _ => IndexedItemKind.Other
    };

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
            _conn.Dispose();
        }
    }
}
