using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class SnapshotInfo
{
    public string Id { get; set; } = string.Empty;
    public int Revision { get; set; }
    public long TimestampMs { get; set; }
    public Actor Actor { get; set; } = new();
    public string Label { get; set; } = string.Empty;

    public JsonObject ToJson() => new()
    {
        ["id"] = Id,
        ["revision"] = Revision,
        ["timestampMs"] = TimestampMs,
        ["actor"] = Actor.ToJson(),
        ["label"] = Label
    };

    public static SnapshotInfo FromJson(JsonObject? json)
    {
        var info = new SnapshotInfo();
        if (json is null) return info;
        info.Id = Json.Str(Json.Get(json, "id"));
        info.Revision = Json.Int(Json.Get(json, "revision"));
        info.TimestampMs = Json.Long(Json.Get(json, "timestampMs"));
        info.Actor = Actor.FromJson(Json.Get(json, "actor") as JsonObject);
        info.Label = Json.Str(Json.Get(json, "label"));
        return info;
    }
}
