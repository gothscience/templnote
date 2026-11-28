using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public interface IDocumentState
{
    Document Document { get; }
    string Apply(Command command, out List<Op> ops);
    string Observe(Op op);
    JsonObject Serialize();
    bool Load(JsonObject json, out string error);
    /// <summary>Restore a historical document snapshot without discarding
    /// implementation-specific metadata (e.g. the CRDT op set).</summary>
    bool LoadFromHistory(JsonObject json, out string error);
    ulong Lamport { get; set; }
}

