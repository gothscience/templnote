using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Patch
{
    public int Revision { get; set; }
    public List<Op> Ops { get; set; } = new();
    public Selection Before { get; set; } = new();
    public Selection After { get; set; } = new();
    public Actor Actor { get; set; } = new();
    public ulong Lamport { get; set; }
    public long TimestampMs { get; set; }

    public bool Empty => Ops.Count == 0;

    public JsonObject ToJson()
    {
        var ops = new JsonArray();
        foreach (var op in Ops) ops.Add(op.ToJson());
        return new JsonObject
        {
            ["revision"] = Revision,
            ["ops"] = ops,
            ["before"] = Before.ToJson(),
            ["after"] = After.ToJson(),
            ["actor"] = Actor.ToJson(),
            ["lamport"] = (long)Lamport,
            ["timestampMs"] = TimestampMs
        };
    }

    public static Patch FromJson(JsonObject? json)
    {
        var patch = new Patch();
        if (json is null) return patch;
        patch.Revision = Json.Int(Json.Get(json, "revision"));
        if (Json.Get(json, "ops") is JsonArray ops)
            foreach (var value in ops) patch.Ops.Add(Op.FromJson(value as JsonObject));
        patch.Before = Selection.FromJson(Json.Get(json, "before") as JsonObject);
        patch.After = Selection.FromJson(Json.Get(json, "after") as JsonObject);
        patch.Actor = Actor.FromJson(Json.Get(json, "actor") as JsonObject);
        patch.Lamport = Json.ULong(Json.Get(json, "lamport"));
        patch.TimestampMs = Json.Long(Json.Get(json, "timestampMs"));
        return patch;
    }

    public Patch Clone()
    {
        var copy = new Patch
        {
            Revision = Revision,
            Before = Before.Clone(),
            After = After.Clone(),
            Actor = Actor.Clone(),
            Lamport = Lamport,
            TimestampMs = TimestampMs
        };
        copy.Ops.AddRange(Ops.Select(o => o.Clone()));
        return copy;
    }
}

