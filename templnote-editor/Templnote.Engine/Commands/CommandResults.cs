using System.Text.Json.Nodes;
using static Templnote.Engine.Command;
using static Templnote.Engine.Op;

namespace Templnote.Engine;

public sealed class ApplyResult
{
    public List<Op> Ops { get; } = new();
    public string Error { get; set; } = string.Empty;
    public bool Ok => Error.Length == 0;
}

public sealed class FormatResult
{
    public string? Text { get; init; }
    public int Start { get; init; }
    public int End { get; init; }
    public bool Ok => Text is not null;
}

