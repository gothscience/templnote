using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.Data.Sqlite;
using Templnote.Engine;
using Templnote.Store;

if (args.Length == 0 || args.Contains("--help"))
{
    Console.WriteLine("usage: templnote-migrate --from <v1-dir> --to <v2-dir> [--journal <v1-journal.sqlite>] [--dry-run] [--report <file>]");
    return 2;
}

string Option(string name, string fallback = "")
{
    var index = Array.IndexOf(args, name);
    return index >= 0 && index + 1 < args.Length ? args[index + 1] : fallback;
}

var from = Option("--from");
var to = Option("--to");
var dryRun = args.Contains("--dry-run");
var reportPath = Option("--report");
if (from.Length == 0 || to.Length == 0)
{
    Console.Error.WriteLine("error: --from and --to are required");
    return 2;
}
if (!Directory.Exists(from))
{
    Console.Error.WriteLine("error: source directory does not exist: " + from);
    return 2;
}

var journalPath = Option("--journal", Path.Combine(
    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Templnote", "cache", "journal.sqlite"));
var report = new JsonObject { ["dryRun"] = dryRun, ["from"] = from, ["to"] = to };
var results = new JsonArray();
var allOk = true;
var newJournal = Path.Combine(to, ".templnote-journal.sqlite");
if (!dryRun) Directory.CreateDirectory(to);
var plannedTargets = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
var indentedOptions = new JsonSerializerOptions { WriteIndented = true };
using var store = dryRun ? null : new DocumentStore(newJournal);

foreach (var source in Directory.EnumerateFiles(from, "*.templnote", SearchOption.AllDirectories))
{
    var entry = new JsonObject { ["source"] = source, ["ok"] = false };
    try
    {
        var node = Json.Parse(File.ReadAllText(source)) as JsonObject;
        if (node is null || Json.Get(node, "blocks") is not JsonArray)
            throw new InvalidOperationException("Invalid v1 document (missing blocks).");

        var oldRevision = Json.Int(Json.Get(node, "tnRevision"));
        var oldLamport = Json.ULong(Json.Get(node, "tnLamport"));
        var journalRevision = ReadJournalRevision(journalPath, source);
        oldRevision = Math.Max(oldRevision, journalRevision);
        var targetName = Path.GetFileName(source);
        var target = Path.Combine(to, targetName);
        var suffix = 2;
        while (File.Exists(target) || !plannedTargets.Add(target))
            target = Path.Combine(to, Path.GetFileNameWithoutExtension(targetName) + " " + suffix++ + ".templnote");

        var converted = (JsonObject)node.DeepClone();
        converted["formatVersion"] = 2;
        converted.Remove("tnRevision");
        converted.Remove("tnLamport");
        converted["format"] = "templnote";
        converted["version"] = 1;

        var before = Json.Canonical(Json.Get(node, "blocks"));
        var after = Json.Canonical(Json.Get(converted, "blocks"));
        if (before != after) throw new InvalidOperationException("Block verification failed.");

        if (!dryRun && store is not null)
        {
            // Recreate the same revision by committing at the previous one.
            if (oldRevision > 0)
            {
                var seed = (JsonObject)converted.DeepClone();
                seed["tnRevision"] = oldRevision - 1;
                File.WriteAllText(target, seed.ToJsonString(indentedOptions));
                var patch = new Patch { Actor = Actor.Import() };
                var committed = store.Commit(target, oldRevision - 1, converted, patch, oldLamport, "migrated");
                if (!committed.Ok) throw new InvalidOperationException("Commit failed: " + committed.Error);
            }
            else store.Initialize(target, converted);
            CopyJournalRows(journalPath, newJournal, source, target);
        }

        entry["target"] = target;
        entry["oldRevision"] = oldRevision;
        entry["newRevision"] = oldRevision > 0 ? oldRevision : 1;
        entry["ok"] = true;
    }
    catch (Exception ex)
    {
        entry["error"] = ex.Message;
        allOk = false;
    }
    results.Add(entry);
}

report["results"] = results;
report["ok"] = allOk;
var json = report.ToJsonString(new JsonSerializerOptions { WriteIndented = true });
if (reportPath.Length > 0) File.WriteAllText(reportPath, json);
Console.WriteLine(json);
return allOk ? 0 : 1;

static int ReadJournalRevision(string journalPath, string path)
{
    if (!File.Exists(journalPath)) return 0;
    try
    {
        using var connection = new SqliteConnection("Data Source=" + journalPath + ";Mode=ReadOnly");
        connection.Open();
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT revision FROM document_state WHERE path = $path";
        command.Parameters.AddWithValue("$path", path);
        var value = command.ExecuteScalar();
        return value is null || value == DBNull.Value ? 0 : Convert.ToInt32(value);
    }
    catch { return 0; }
}

static void CopyJournalRows(string oldJournal, string newJournal, string oldPath, string newPath)
{
    if (!File.Exists(oldJournal)) return;
    try
    {
        using var source = new SqliteConnection("Data Source=" + oldJournal + ";Mode=ReadOnly");
        source.Open();
        using var target = new SqliteConnection("Data Source=" + newJournal);
        target.Open();
        CopyRows(source, target,
            "SELECT revision, patch_json, timestamp FROM patches WHERE path = $old",
            "INSERT INTO patches(path, revision, patch_json, timestamp) VALUES($path, $revision, $patch, $timestamp)",
            oldPath, newPath, new Dictionary<string, string> { ["patch_json"] = "patch" });
        CopyRows(source, target,
            "SELECT id, revision, timestamp, actor_json, label, document_json FROM snapshots WHERE path = $old",
            "INSERT INTO snapshots(id, path, revision, timestamp, actor_json, label, document_json) VALUES($id, $path, $revision, $timestamp, $actor, $label, $document)",
            oldPath, newPath, new Dictionary<string, string>
            {
                ["actor_json"] = "actor",
                ["document_json"] = "document"
            });
    }
    catch { /* journal history is best-effort; the document itself is authoritative */ }
}

static void CopyRows(SqliteConnection source, SqliteConnection target, string select, string insert,
    string oldPath, string newPath, Dictionary<string, string>? names = null)
{
    using var tx = target.BeginTransaction();
    using var read = source.CreateCommand();
    read.CommandText = select;
    read.Parameters.AddWithValue("$old", oldPath);
    using var reader = read.ExecuteReader();
    while (reader.Read())
    {
        using var write = target.CreateCommand();
        write.Transaction = tx;
        write.CommandText = insert;
        write.Parameters.AddWithValue("$path", newPath);
        for (var i = 0; i < reader.FieldCount; ++i)
        {
            var column = reader.GetName(i);
            var parameter = names is not null && names.TryGetValue(column, out var mapped) ? mapped : column;
            write.Parameters.AddWithValue("$" + parameter, reader.GetValue(i));
        }
        try { write.ExecuteNonQuery(); } catch { /* duplicate or incompatible row */ }
    }
    tx.Commit();
}
