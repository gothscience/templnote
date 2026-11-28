using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Actor
{
    public enum ActorKind : byte { Human, Agent, Pipeline, System, Import }

    public string Id { get; set; } = string.Empty;
    public ActorKind Kind { get; set; } = ActorKind.Human;
    public string DisplayName { get; set; } = string.Empty;

    public static Actor Human(string id = "local-human")
        => new() { Id = id, Kind = ActorKind.Human, DisplayName = "User" };
    public static Actor Agent(string id, string name = "")
        => new() { Id = id, Kind = ActorKind.Agent, DisplayName = name.Length == 0 ? id : name };
    public static Actor Pipeline(string id, string name = "")
        => new() { Id = id, Kind = ActorKind.Pipeline, DisplayName = name.Length == 0 ? id : name };
    public static Actor System()
        => new() { Id = "system", Kind = ActorKind.System, DisplayName = "System" };
    public static Actor Import()
        => new() { Id = "import", Kind = ActorKind.Import, DisplayName = "Import" };

    public bool IsAgent => Kind is ActorKind.Agent or ActorKind.Pipeline;

    public string KindName => Kind switch
    {
        ActorKind.Human => "human",
        ActorKind.Agent => "agent",
        ActorKind.Pipeline => "pipeline",
        ActorKind.System => "system",
        ActorKind.Import => "import",
        _ => "unknown"
    };

    public JsonObject ToJson() => new()
    {
        ["id"] = Id,
        ["kind"] = KindName,
        ["displayName"] = DisplayName
    };

    public static Actor FromJson(JsonObject? json)
    {
        var actor = new Actor();
        if (json is null) return actor;
        actor.Id = Json.Str(Json.Get(json, "id"));
        actor.DisplayName = Json.Str(Json.Get(json, "displayName"));
        actor.Kind = Json.Str(Json.Get(json, "kind")) switch
        {
            "human" => ActorKind.Human,
            "agent" => ActorKind.Agent,
            "pipeline" => ActorKind.Pipeline,
            "system" => ActorKind.System,
            "import" => ActorKind.Import,
            _ => ActorKind.Human
        };
        return actor;
    }

    public Actor Clone() => new() { Id = Id, Kind = Kind, DisplayName = DisplayName };
}

