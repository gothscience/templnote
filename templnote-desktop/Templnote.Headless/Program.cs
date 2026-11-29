using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Store;
using static Templnote.Engine.Command;

if (args.Length < 2)
    return Fail("usage: templnote-headless <command> <file> [json|commands.json]");

var command = args[0];
var path = args[1];

int ApplyCommands(JsonArray commands)
{
    using var store = new DocumentStore();
    var loaded = store.Load(path);
    if (!loaded.Ok) return Fail(loaded.Error);

    var session = new EditorSession();
    if (!session.LoadJson(loaded.Value.Document, out var loadError)) return Fail(loadError);

    var combined = new Patch { Actor = Actor.System() };
    foreach (var value in commands)
    {
        var parsed = Command.FromJson(value as JsonObject, out var commandError);
        if (commandError.Length > 0) return Fail(commandError);
        var applied = session.Apply(parsed);
        if (!applied.Ok) return Fail(applied.Error);
        combined.Ops.AddRange(applied.Value.Ops);
    }

    var committed = store.Commit(path, loaded.Value.Revision, session.ToJson(), combined,
        session.Lamport, "headless-cli");
    if (!committed.Ok) return Fail(committed.Error);
    Console.WriteLine(Json.Serialize(session.ToJson()));
    Console.WriteLine("revision=" + committed.Value.Revision);
    return 0;
}

if (command == "apply")
{
    if (args.Length < 3) return Fail("apply requires a command JSON argument");
    JsonObject? parsed;
    try { parsed = Json.Parse(args[2]) as JsonObject; }
    catch (Exception ex) { return Fail("invalid command JSON: " + ex.Message); }
    if (parsed is null) return Fail("invalid command JSON");
    return ApplyCommands(new JsonArray(parsed));
}

if (command == "script")
{
    if (args.Length < 3) return Fail("script requires a commands file");
    JsonNode? node;
    try { node = Json.Parse(File.ReadAllText(args[2])); }
    catch (Exception ex) { return Fail("failed to read commands file: " + ex.Message); }
    if (node is not JsonArray array) return Fail("commands file must contain a JSON array");
    return ApplyCommands(array);
}

if (command == "versions")
{
    using var store = new DocumentStore();
    var array = new JsonArray();
    foreach (var version in store.Versions(path)) array.Add(version.ToJson());
    Console.WriteLine(array.ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true }));
    return 0;
}

return Fail("unknown command: " + command);

static int Fail(string message)
{
    Console.Error.WriteLine("error: " + message);
    return 1;
}
