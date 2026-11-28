using System.Diagnostics;
using System.Text.Json.Nodes;
using Templnote.Core;
using Templnote.Engine;
using Templnote.Store;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class MigratorHeadlessTests
{
    private static string Dotnet => Environment.GetEnvironmentVariable("DOTNET_HOST_PATH") is { Length: > 0 } p && File.Exists(p)
        ? p : @"C:\Program Files\dotnet\dotnet.exe";

    private static (bool Ok, string Output) Run(string dll, params string[] args)
    {
        var psi = new ProcessStartInfo(Dotnet)
        {
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false
        };
        psi.ArgumentList.Add(dll);
        foreach (var arg in args) psi.ArgumentList.Add(arg);
        using var process = Process.Start(psi)!;
        var output = process.StandardOutput.ReadToEnd() + process.StandardError.ReadToEnd();
        Assert.True(process.WaitForExit(30000), "process timed out");
        return (process.ExitCode == 0, output);
    }

    private static string Dll(string project, string assembly)
    {
        var root = AppContext.BaseDirectory;
        while (Directory.GetParent(root) is { } parent)
        {
            root = parent.FullName;
            if (File.Exists(Path.Combine(root, "Templnote.slnx"))) break;
        }
        return Path.GetFullPath(Path.Combine(root, "artifacts", "bin", project,
            "Debug", "net10.0", assembly + ".dll"));
    }

    [Fact]
    public void MigratorConvertsV1DocumentToV2()
    {
        var root = Path.Combine(Path.GetTempPath(), "tn-migrate-tests-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            var from = Path.Combine(root, "v1");
            var to = Path.Combine(root, "v2");
            Directory.CreateDirectory(from);
            var source = Path.Combine(from, "note.templnote");
            File.WriteAllText(source, new JsonObject
            {
                ["format"] = "templnote",
                ["version"] = 1,
                ["blocks"] = new JsonArray
                {
                    new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "Hello migration" }
                },
                ["tnRevision"] = 3,
                ["tnLamport"] = 7
            }.ToJsonString());

            var dry = Run(Dll("Templnote.Migrator", "Templnote.Migrator"),
                "--from", from, "--to", to, "--dry-run");
            Assert.True(dry.Ok, dry.Output);
            Assert.Contains("\"ok\": true", dry.Output);
            Assert.False(File.Exists(Path.Combine(to, "note.templnote")));

            var migrated = Run(Dll("Templnote.Migrator", "Templnote.Migrator"), "--from", from, "--to", to);
            Assert.True(migrated.Ok, migrated.Output);
            var target = Path.Combine(to, "note.templnote");
            Assert.True(File.Exists(target));
            var node = Json.Parse(File.ReadAllText(target)) as JsonObject;
            Assert.Equal(2, Json.Int(Json.Get(node, "formatVersion")));
            Assert.Equal("Hello migration", Json.Str(Json.Get((Json.Get(node, "blocks") as JsonArray)?[0] as JsonObject, "text")));

            using var store = new DocumentStore(Path.Combine(to, ".templnote-journal.sqlite"));
            Assert.Equal(3, store.CurrentRevision(target));
        }
        finally { try { Directory.Delete(root, true); } catch { /* best effort */ } }
    }

    [Fact]
    public void HeadlessAppliesCommandsAndListsVersions()
    {
        var root = Path.Combine(Path.GetTempPath(), "tn-headless-tests-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            var path = Path.Combine(root, "note.templnote");
            File.WriteAllText(path, new JsonObject
            {
                ["format"] = "templnote",
                ["version"] = 1,
                ["blocks"] = new JsonArray
                {
                    new JsonObject { ["id"] = "b1", ["type"] = "paragraph", ["text"] = "Hello" }
                },
                ["tnRevision"] = 0
            }.ToJsonString());

            var command = Command.SetText("b1", "Goodbye").ToJson();
            var applied = Run(Dll("Templnote.Headless", "Templnote.Headless"), "apply", path, Json.Serialize(command));
            Assert.True(applied.Ok, applied.Output);
            Assert.Contains("revision=1", applied.Output);

            var versions = Run(Dll("Templnote.Headless", "Templnote.Headless"), "versions", path);
            Assert.True(versions.Ok, versions.Output);
            Assert.Contains("\"revision\": 1", versions.Output);
            Assert.Equal("Goodbye", Json.Str(Json.Get((Json.Get(Json.Parse(File.ReadAllText(path)) as JsonObject, "blocks") as JsonArray)?[0] as JsonObject, "text")));
        }
        finally { try { Directory.Delete(root, true); } catch { /* best effort */ } }
    }
}
