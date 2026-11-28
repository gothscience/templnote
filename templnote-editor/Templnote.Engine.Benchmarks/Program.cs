using System.Text.Json.Nodes;
using BenchmarkDotNet.Attributes;
using BenchmarkDotNet.Running;
using Templnote.Engine;
using static Templnote.Engine.Command;

namespace Templnote.Engine.Benchmarks;

[MemoryDiagnoser]
public class EngineBenchmarks
{
    private static JsonObject Doc() => new()
    {
        ["format"] = "templnote",
        ["version"] = 1,
        ["blocks"] = new JsonArray
        {
            new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = string.Empty }
        }
    };

    [Benchmark]
    public int JsonEngineApply500Edits()
    {
        var session = new EditorSession();
        session.LoadJson(Doc(), out _);
        var count = 0;
        for (var i = 0; i < 500; ++i)
            if (session.Apply(Command.InsertText("b1", i, "x")).Ok) ++count;
        return count;
    }

    [Benchmark]
    public int JsonEngineApply500EditsLightweight()
    {
        var session = new EditorSession { LightweightHistory = true };
        session.LoadJson(Doc(), out _);
        var count = 0;
        for (var i = 0; i < 500; ++i)
            if (session.Apply(Command.InsertText("b1", i, "x")).Ok) ++count;
        return count;
    }

    [Benchmark]
    public int CommandsOnlyApply500Edits()
    {
        var document = new Document();
        document.FromJson(Doc(), out _);
        var count = 0;
        for (var i = 0; i < 500; ++i)
        {
            var command = Command.InsertText("b1", i, "x");
            command.Actor = Actor.Human();
            if (Commands.Apply(document, command).Ok) ++count;
        }
        return count;
    }

    [Benchmark]
    public int SerializeDocument500Times()
    {
        var document = new Document();
        document.FromJson(Doc(), out _);
        var count = 0;
        for (var i = 0; i < 500; ++i)
        {
            document.UpdateBlockText("b1", new string('x', i));
            count += Json.Serialize(document.ToJson()).Length;
        }
        return count;
    }

    [Benchmark]
    public int CrdtRebuild300Edits()
    {
        var state = new CrdtDocumentState();
        state.Load(Doc(), out _);
        for (var i = 0; i < 300; ++i)
        {
            var command = Command.InsertText("b1", i, "x");
            command.Lamport = (ulong)(i + 1);
            command.Actor = Actor.Agent("bench");
            state.Apply(command, out _);
        }
        return state.OpSet().Count;
    }

    [Benchmark]
    public int CrdtMerge200Ops()
    {
        var a = new CrdtDocumentState();
        var b = new CrdtDocumentState();
        a.Load(Doc(), out _);
        b.Load(Doc(), out _);
        for (var i = 0; i < 200; ++i)
        {
            var command = Command.InsertText("b1", i, "x");
            command.Lamport = (ulong)(i + 1);
            command.Actor = Actor.Agent("a");
            a.Apply(command, out _);
        }
        return b.Merge(a.OpSet());
    }
}

public static class Program
{
    public static void Main(string[] args) => BenchmarkSwitcher.FromAssembly(typeof(Program).Assembly).Run(args);
}
