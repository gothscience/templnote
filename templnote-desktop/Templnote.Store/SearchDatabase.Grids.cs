using System.Text.Json.Nodes;
using Microsoft.Data.Sqlite;
using Templnote.Engine;

namespace Templnote.Store;

public sealed record GridRowRecord(
    string DocPath,
    string GridId,
    string RowId,
    string Title,
    Dictionary<string, string> Properties,
    long CreatedAt,
    long UpdatedAt);

public sealed record IndexedGridRecord(
    GridSchema Schema,
    string FolderPath,
    long UpdatedAt);

public sealed partial class SearchDatabase
{
    public void UpsertGrid(GridSchema schema, string folderPath, long updatedAt)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();
            using (var cmd = _conn.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = """
                    INSERT INTO databases (id, folder_path, title, schema_json, updated_at)
                    VALUES ($id, $folder, $title, $json, $updated)
                    ON CONFLICT(id) DO UPDATE SET
                        folder_path = excluded.folder_path,
                        title = excluded.title,
                        schema_json = excluded.schema_json,
                        updated_at = excluded.updated_at;
                    """;
                cmd.Parameters.AddWithValue("$id", schema.Id);
                cmd.Parameters.AddWithValue("$folder", folderPath);
                cmd.Parameters.AddWithValue("$title", schema.Title);
                cmd.Parameters.AddWithValue("$json", schema.ToJson().ToJsonString());
                cmd.Parameters.AddWithValue("$updated", updatedAt);
                cmd.ExecuteNonQuery();
            }

            using (var delProps = _conn.CreateCommand())
            {
                delProps.Transaction = tx;
                delProps.CommandText = "DELETE FROM db_properties WHERE database_id = $id;";
                delProps.Parameters.AddWithValue("$id", schema.Id);
                delProps.ExecuteNonQuery();
            }

            for (int i = 0; i < schema.Properties.Count; i++)
            {
                var prop = schema.Properties[i];
                using var insProp = _conn.CreateCommand();
                insProp.Transaction = tx;
                insProp.CommandText = """
                    INSERT INTO db_properties (database_id, prop_id, name, type, config_json, position)
                    VALUES ($dbId, $propId, $name, $type, $cfg, $pos);
                    """;
                insProp.Parameters.AddWithValue("$dbId", schema.Id);
                insProp.Parameters.AddWithValue("$propId", prop.Id);
                insProp.Parameters.AddWithValue("$name", prop.Name);
                insProp.Parameters.AddWithValue("$type", prop.Type.ToString());
                insProp.Parameters.AddWithValue("$cfg", prop.ToJson().ToJsonString());
                insProp.Parameters.AddWithValue("$pos", i);
                insProp.ExecuteNonQuery();
            }

            tx.Commit();
        }
    }

    public void DeleteGridByFolder(string folderPath)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = "DELETE FROM databases WHERE folder_path = $folder;";
            cmd.Parameters.AddWithValue("$folder", folderPath);
            cmd.ExecuteNonQuery();
        }
    }

    public void UpdateGridFolderPath(string gridId, string oldFolder, string newFolder)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();
            using (var cmd = _conn.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = "UPDATE databases SET folder_path = $newFolder WHERE id = $id;";
                cmd.Parameters.AddWithValue("$newFolder", newFolder);
                cmd.Parameters.AddWithValue("$id", gridId);
                cmd.ExecuteNonQuery();
            }

            var oldPrefix = oldFolder.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) + Path.DirectorySeparatorChar;
            var newPrefix = newFolder.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) + Path.DirectorySeparatorChar;

            var likePrefix = oldPrefix
                .Replace("\\", "\\\\")
                .Replace("%", "\\%")
                .Replace("_", "\\_") + "%";

            using (var rowsCmd = _conn.CreateCommand())
            {
                rowsCmd.Transaction = tx;
                rowsCmd.CommandText = """
                    UPDATE db_rows
                    SET doc_path = $newPrefix || substr(doc_path, length($oldPrefix) + 1)
                    WHERE database_id = $id AND doc_path LIKE $likePrefix ESCAPE '\';
                    """;
                rowsCmd.Parameters.AddWithValue("$newPrefix", newPrefix);
                rowsCmd.Parameters.AddWithValue("$oldPrefix", oldPrefix);
                rowsCmd.Parameters.AddWithValue("$id", gridId);
                rowsCmd.Parameters.AddWithValue("$likePrefix", likePrefix);
                rowsCmd.ExecuteNonQuery();
            }

            using (var relSrc = _conn.CreateCommand())
            {
                relSrc.Transaction = tx;
                relSrc.CommandText = """
                    UPDATE db_relations
                    SET source_doc = $newPrefix || substr(source_doc, length($oldPrefix) + 1)
                    WHERE source_doc LIKE $likePrefix ESCAPE '\';
                    """;
                relSrc.Parameters.AddWithValue("$newPrefix", newPrefix);
                relSrc.Parameters.AddWithValue("$oldPrefix", oldPrefix);
                relSrc.Parameters.AddWithValue("$likePrefix", likePrefix);
                relSrc.ExecuteNonQuery();
            }

            using (var relTgt = _conn.CreateCommand())
            {
                relTgt.Transaction = tx;
                relTgt.CommandText = """
                    UPDATE db_relations
                    SET target_doc = $newPrefix || substr(target_doc, length($oldPrefix) + 1)
                    WHERE target_doc LIKE $likePrefix ESCAPE '\';
                    """;
                relTgt.Parameters.AddWithValue("$newPrefix", newPrefix);
                relTgt.Parameters.AddWithValue("$oldPrefix", oldPrefix);
                relTgt.Parameters.AddWithValue("$likePrefix", likePrefix);
                relTgt.ExecuteNonQuery();
            }

            tx.Commit();
        }
    }

    public void RenameGridRowPath(string oldDocPath, string newDocPath)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();
            using (var cmd = _conn.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = "UPDATE db_rows SET doc_path = $newPath WHERE doc_path = $oldPath;";
                cmd.Parameters.AddWithValue("$newPath", newDocPath);
                cmd.Parameters.AddWithValue("$oldPath", oldDocPath);
                cmd.ExecuteNonQuery();
            }
            using (var relSrc = _conn.CreateCommand())
            {
                relSrc.Transaction = tx;
                relSrc.CommandText = "UPDATE db_relations SET source_doc = $newPath WHERE source_doc = $oldPath;";
                relSrc.Parameters.AddWithValue("$newPath", newDocPath);
                relSrc.Parameters.AddWithValue("$oldPath", oldDocPath);
                relSrc.ExecuteNonQuery();
            }
            using (var relTgt = _conn.CreateCommand())
            {
                relTgt.Transaction = tx;
                relTgt.CommandText = "UPDATE db_relations SET target_doc = $newPath WHERE target_doc = $oldPath;";
                relTgt.Parameters.AddWithValue("$newPath", newDocPath);
                relTgt.Parameters.AddWithValue("$oldPath", oldDocPath);
                relTgt.ExecuteNonQuery();
            }
            tx.Commit();
        }
    }

    public List<IndexedGridRecord> LoadAllGrids()
    {
        var results = new List<IndexedGridRecord>();
        lock (_gate)
        {
            if (_disposed) return results;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = "SELECT folder_path, schema_json, updated_at FROM databases ORDER BY title COLLATE NOCASE;";
            using var reader = cmd.ExecuteReader();
            while (reader.Read())
            {
                var folder = reader.GetString(0);
                var jsonStr = reader.GetString(1);
                var updated = reader.GetInt64(2);
                if (Json.Parse(jsonStr) is JsonObject obj && GridSchema.FromJson(obj) is { } schema)
                    results.Add(new IndexedGridRecord(schema, folder, updated));
            }
        }
        return results;
    }

    public IndexedGridRecord? GetGrid(string idOrFolder)
    {
        lock (_gate)
        {
            if (_disposed) return null;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = """
                SELECT folder_path, schema_json, updated_at
                FROM databases
                WHERE id = $key OR folder_path = $key
                LIMIT 1;
                """;
            cmd.Parameters.AddWithValue("$key", idOrFolder);
            using var reader = cmd.ExecuteReader();
            if (!reader.Read()) return null;
            var folder = reader.GetString(0);
            var jsonStr = reader.GetString(1);
            var updated = reader.GetInt64(2);
            if (Json.Parse(jsonStr) is JsonObject obj && GridSchema.FromJson(obj) is { } schema)
                return new IndexedGridRecord(schema, folder, updated);
            return null;
        }
    }

    public void UpsertGridRow(
        string docPath,
        string gridId,
        string rowId,
        string title,
        IReadOnlyDictionary<string, string> properties,
        long createdAt,
        long updatedAt,
        IEnumerable<(string PropId, string TargetDoc)>? relations = null)
    {
        lock (_gate)
        {
            if (_disposed) return;
            var propsObj = new JsonObject();
            foreach (var kv in properties) propsObj[kv.Key] = kv.Value;

            using var tx = _conn.BeginTransaction();
            using (var cmd = _conn.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = """
                    INSERT INTO db_rows (doc_path, database_id, row_id, title, props_json, created_at, updated_at)
                    VALUES ($path, $dbId, $rowId, $title, $props, $created, $updated)
                    ON CONFLICT(doc_path) DO UPDATE SET
                        database_id = excluded.database_id,
                        row_id = COALESCE(excluded.row_id, db_rows.row_id),
                        title = excluded.title,
                        props_json = excluded.props_json,
                        updated_at = excluded.updated_at;
                    """;
                cmd.Parameters.AddWithValue("$path", docPath);
                cmd.Parameters.AddWithValue("$dbId", gridId);
                cmd.Parameters.AddWithValue("$rowId", string.IsNullOrWhiteSpace(rowId) ? DBNull.Value : rowId);
                cmd.Parameters.AddWithValue("$title", title);
                cmd.Parameters.AddWithValue("$props", propsObj.ToJsonString());
                cmd.Parameters.AddWithValue("$created", createdAt);
                cmd.Parameters.AddWithValue("$updated", updatedAt);
                cmd.ExecuteNonQuery();
            }

            using (var delRel = _conn.CreateCommand())
            {
                delRel.Transaction = tx;
                delRel.CommandText = "DELETE FROM db_relations WHERE source_doc = $src;";
                delRel.Parameters.AddWithValue("$src", docPath);
                delRel.ExecuteNonQuery();
            }

            if (relations is not null)
            {
                foreach (var (propId, targetDoc) in relations)
                {
                    if (string.IsNullOrWhiteSpace(propId) || string.IsNullOrWhiteSpace(targetDoc)) continue;
                    using var insRel = _conn.CreateCommand();
                    insRel.Transaction = tx;
                    insRel.CommandText = """
                        INSERT OR IGNORE INTO db_relations (source_doc, prop_id, target_doc)
                        VALUES ($src, $prop, $target);
                        """;
                    insRel.Parameters.AddWithValue("$src", docPath);
                    insRel.Parameters.AddWithValue("$prop", propId);
                    insRel.Parameters.AddWithValue("$target", targetDoc);
                    insRel.ExecuteNonQuery();
                }
            }

            tx.Commit();
        }
    }

    public void DeleteGridRow(string docPath)
    {
        lock (_gate)
        {
            if (_disposed) return;
            using var tx = _conn.BeginTransaction();
            using (var cmd = _conn.CreateCommand())
            {
                cmd.Transaction = tx;
                cmd.CommandText = "DELETE FROM db_rows WHERE doc_path = $path;";
                cmd.Parameters.AddWithValue("$path", docPath);
                cmd.ExecuteNonQuery();
            }
            using (var rel = _conn.CreateCommand())
            {
                rel.Transaction = tx;
                rel.CommandText = "DELETE FROM db_relations WHERE source_doc = $path OR target_doc = $path;";
                rel.Parameters.AddWithValue("$path", docPath);
                rel.ExecuteNonQuery();
            }
            tx.Commit();
        }
    }

    public List<GridRowRecord> LoadGridRows(string gridId)
    {
        var rows = new List<GridRowRecord>();
        lock (_gate)
        {
            if (_disposed) return rows;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = """
                SELECT doc_path, database_id, COALESCE(row_id, ''), title, props_json, created_at, updated_at
                FROM db_rows
                WHERE database_id = $dbId
                ORDER BY updated_at DESC;
                """;
            cmd.Parameters.AddWithValue("$dbId", gridId);
            using var reader = cmd.ExecuteReader();
            while (reader.Read())
            {
                var docPath = reader.GetString(0);
                var dbId = reader.GetString(1);
                var rowId = reader.GetString(2);
                var title = reader.GetString(3);
                var propsJson = reader.GetString(4);
                var created = reader.GetInt64(5);
                var updated = reader.GetInt64(6);
                var props = new Dictionary<string, string>(StringComparer.Ordinal);
                if (Json.Parse(propsJson) is JsonObject obj)
                {
                    foreach (var kv in obj)
                    {
                        if (!string.IsNullOrEmpty(kv.Key) && kv.Value is not null)
                            props[kv.Key] = Json.Str(kv.Value);
                    }
                }
                rows.Add(new GridRowRecord(docPath, dbId, rowId, title, props, created, updated));
            }
        }
        return rows;
    }

    public Dictionary<string, Dictionary<string, string>> LoadRowPropertiesMap(IEnumerable<string> docPaths)
    {
        var map = new Dictionary<string, Dictionary<string, string>>(StringComparer.OrdinalIgnoreCase);
        lock (_gate)
        {
            if (_disposed) return map;
            foreach (var docPath in docPaths.Distinct(StringComparer.OrdinalIgnoreCase))
            {
                using var cmd = _conn.CreateCommand();
                cmd.CommandText = "SELECT title, props_json FROM db_rows WHERE doc_path = $path LIMIT 1;";
                cmd.Parameters.AddWithValue("$path", docPath);
                using var reader = cmd.ExecuteReader();
                if (!reader.Read()) continue;
                var props = new Dictionary<string, string>(StringComparer.Ordinal)
                {
                    ["title"] = reader.GetString(0)
                };
                if (Json.Parse(reader.GetString(1)) is JsonObject obj)
                {
                    foreach (var kv in obj)
                        if (!string.IsNullOrEmpty(kv.Key) && kv.Value is not null)
                            props[kv.Key] = Json.Str(kv.Value);
                }
                map[docPath] = props;
            }
        }
        return map;
    }

    public string? GetRowPathByRowId(string rowId)
    {
        if (string.IsNullOrWhiteSpace(rowId)) return null;
        lock (_gate)
        {
            if (_disposed) return null;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = "SELECT doc_path FROM db_rows WHERE row_id = $rowId LIMIT 1;";
            cmd.Parameters.AddWithValue("$rowId", rowId);
            return cmd.ExecuteScalar() as string;
        }
    }

    public string? GetRowIdByPath(string docPath)
    {
        if (string.IsNullOrWhiteSpace(docPath)) return null;
        lock (_gate)
        {
            if (_disposed) return null;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = "SELECT row_id FROM db_rows WHERE doc_path = $path LIMIT 1;";
            cmd.Parameters.AddWithValue("$path", docPath);
            var value = cmd.ExecuteScalar();
            return value is string s && s.Length > 0 ? s : null;
        }
    }

    public Dictionary<string, string> LoadRowPathsByRowIds(IEnumerable<string> rowIds)
    {
        var map = new Dictionary<string, string>(StringComparer.Ordinal);
        lock (_gate)
        {
            if (_disposed) return map;
            foreach (var rowId in rowIds.Where(id => !string.IsNullOrWhiteSpace(id)).Distinct(StringComparer.Ordinal))
            {
                using var cmd = _conn.CreateCommand();
                cmd.CommandText = "SELECT doc_path FROM db_rows WHERE row_id = $rowId LIMIT 1;";
                cmd.Parameters.AddWithValue("$rowId", rowId);
                if (cmd.ExecuteScalar() is string path && path.Length > 0)
                    map[rowId] = path;
            }
        }
        return map;
    }

    public Dictionary<string, string> LoadRowTitlesByRowIds(IEnumerable<string> rowIds)
    {
        var map = new Dictionary<string, string>(StringComparer.Ordinal);
        lock (_gate)
        {
            if (_disposed) return map;
            foreach (var rowId in rowIds.Where(id => !string.IsNullOrWhiteSpace(id)).Distinct(StringComparer.Ordinal))
            {
                using var cmd = _conn.CreateCommand();
                cmd.CommandText = "SELECT title FROM db_rows WHERE row_id = $rowId LIMIT 1;";
                cmd.Parameters.AddWithValue("$rowId", rowId);
                if (cmd.ExecuteScalar() is string title)
                    map[rowId] = title;
            }
        }
        return map;
    }

    public List<(string DocPath, string RowId)> LoadRowsReferencingTarget(string targetDocPath)
        => LoadRowsReferencingTargetCore("rel.target_doc = $target", targetDocPath);

    public List<(string DocPath, string RowId)> LoadRowsReferencingTargetPrefix(string targetFolderPrefix)
    {
        var prefix = targetFolderPrefix.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
            + Path.DirectorySeparatorChar + "%";
        return LoadRowsReferencingTargetCore("rel.target_doc LIKE $target", prefix);
    }

    private List<(string DocPath, string RowId)> LoadRowsReferencingTargetCore(string where, string parameter)
    {
        var results = new List<(string, string)>();
        lock (_gate)
        {
            if (_disposed) return results;
            using var cmd = _conn.CreateCommand();
            cmd.CommandText = $"""
                SELECT DISTINCT r.doc_path, COALESCE(r.row_id, '')
                FROM db_relations rel
                JOIN db_rows r ON r.doc_path = rel.source_doc
                WHERE {where};
                """;
            cmd.Parameters.AddWithValue("$target", parameter);
            using var reader = cmd.ExecuteReader();
            while (reader.Read())
                results.Add((reader.GetString(0), reader.GetString(1)));
        }
        return results;
    }
}
