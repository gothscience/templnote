using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public sealed class ExternalDocumentState : IDocumentState
{
    private Document? _document;
    public ulong Lamport { get; set; }

    public ExternalDocumentState(Document? document = null) => _document = document;

    public Document Document => _document ?? throw new InvalidOperationException("No external document.");
    public void SetDocument(Document? document) => _document = document;

    public string Apply(Command command, out List<Op> ops)
    {
        if (_document is null) { ops = new List<Op>(); return "No external document."; }
        var result = Commands.Apply(_document, command);
        if (!result.Ok) { ops = result.Ops; return result.Error; }
        ops = result.Ops;
        foreach (var op in ops) Lamport = Math.Max(Lamport, op.Lamport);
        return string.Empty;
    }

    public string Observe(Op op)
    {
        JsonDocumentState.SetMetadataSource(_document);
        try { return Apply(JsonDocumentState.CommandFromOp(op, true), out _); }
        finally { JsonDocumentState.SetMetadataSource(null); }
    }

    public JsonObject Serialize() => _document?.ToJson() ?? new JsonObject();

    public bool Load(JsonObject json, out string error)
    {
        if (_document is null) { error = string.Empty; return false; }
        return _document.FromJson(json, out error);
    }

    public bool LoadFromHistory(JsonObject json, out string error) => Load(json, out error);
}

