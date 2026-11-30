using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Nodes;
using BenchmarkDotNet.Attributes;
using BenchmarkDotNet.Running;
using Templnote.Core;
using Templnote.Engine;
using Templnote.Plugins;
using Templnote.Store;

namespace Templnote.Startup.Benchmarks;

[MemoryDiagnoser]
public class StartupLoadBenchmarks
{
    private string _tempDir = string.Empty;
    private string _doc10kPath = string.Empty;
    private string _journalPath = string.Empty;
    private DocumentStore _store = null!;
    private JsonObject _loaded10kJson = null!;

    [GlobalSetup]
    public void Setup()
    {
        _tempDir = Path.Combine(Path.GetTempPath(), "tn-startup-bench-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tempDir);
        _doc10kPath = Path.Combine(_tempDir, "doc-10k.templnote");
        _journalPath = Path.Combine(_tempDir, "journal.sqlite");

        var blocks = new JsonArray();
        for (var i = 0; i < 10_000; i++)
        {
            blocks.Add(new JsonObject
            {
                ["id"] = $"b{i:D5}",
                ["type"] = i % 20 == 0 ? "heading" : "paragraph",
                ["headingLevel"] = i % 20 == 0 ? 2 : 0,
                ["text"] = $"Block {i}: **bold** and *italic* sample text with `inline` code for startup benchmark."
            });
        }
        var doc = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = blocks
        };
        File.WriteAllText(_doc10kPath, doc.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));

        _store = new DocumentStore(_journalPath);
        _loaded10kJson = _store.Load(_doc10kPath).Value.Document;
    }

    [GlobalCleanup]
    public void Cleanup()
    {
        _store.Dispose();
        try { Directory.Delete(_tempDir, true); } catch { }
    }

    [Benchmark]
    public bool StoreLoad10k()
    {
        return _store.Load(_doc10kPath).Ok;
    }

    [Benchmark]
    public int StoreLoadIntoSession10k()
    {
        var session = new EditorSession { LightweightHistory = true };
        _store.LoadIntoSession(_doc10kPath, session);
        return session.Document.Count;
    }

    [Benchmark]
    public int EngineLoadJson10k()
    {
        var session = new EditorSession { LightweightHistory = true };
        session.LoadJson(_loaded10kJson, out _);
        return session.Document.Count;
    }

    [Benchmark]
    public int EngineToJson10k()
    {
        var session = new EditorSession { LightweightHistory = true };
        session.LoadJson(_loaded10kJson, out _);
        return ((JsonArray)session.ToJson()["blocks"]!).Count;
    }

    [Benchmark]
    public int SearchIndexSync10k()
    {
        var search = new SearchIndex(_tempDir);
        search.SyncIncremental();
        return search.Count;
    }

    [Benchmark]
    public int PluginManagerInit()
    {
        var pm = new PluginManager(new PluginPaths
        {
            ConfigDirectory = Path.Combine(_tempDir, "cfg"),
            PluginsDirectory = Path.Combine(_tempDir, "plugins"),
            PluginSettingsDirectory = Path.Combine(_tempDir, "plugin-settings"),
            CacheDirectory = Path.Combine(_tempDir, "cache"),
            BundledSourceDirectory = Path.Combine(_tempDir, "bundled-none")
        });
        return pm.Plugins.Count;
    }
}

public static class Program
{
    public static int Main(string[] args)
    {
        if (args.Length > 0 && args[0] == "--app-startup")
        {
            return RunAppStartupHarness(args.Skip(1).ToArray());
        }

        BenchmarkSwitcher.FromAssembly(typeof(Program).Assembly).Run(args);
        return 0;
    }

    private static int RunAppStartupHarness(string[] args)
    {
        var runs = 3;
        var blocks = 10_000;
        string? exePath = null;
        for (var i = 0; i < args.Length; i++)
        {
            if (args[i] == "--runs" && i + 1 < args.Length && int.TryParse(args[++i], out var r)) runs = Math.Max(1, r);
            else if (args[i] == "--blocks" && i + 1 < args.Length && int.TryParse(args[++i], out var b)) blocks = Math.Max(1, b);
            else if (args[i] == "--exe" && i + 1 < args.Length) exePath = args[++i];
        }

        exePath ??= FindAppExe();
        if (exePath is null || !File.Exists(exePath))
        {
            Console.Error.WriteLine("Could not locate Templnote.App.exe. Build Templnote.App (-p:Platform=x64) or pass --exe <path>.");
            return 1;
        }

        var tmpDir = Path.Combine(Path.GetTempPath(), "tn-app-startup-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmpDir);
        var docPath = Path.Combine(tmpDir, $"bench-{blocks}.templnote");
        try
        {
            var arr = new JsonArray();
            for (var i = 0; i < blocks; i++)
            {
                arr.Add(new JsonObject
                {
                    ["id"] = $"b{i:D5}",
                    ["type"] = i % 20 == 0 ? "heading" : "paragraph",
                    ["headingLevel"] = i % 20 == 0 ? 2 : 0,
                    ["text"] = $"Block {i}: **bold** and *italic* sample text for startup benchmark."
                });
            }
            var doc = new JsonObject { ["format"] = "templnote", ["version"] = 1, ["blocks"] = arr };
            File.WriteAllText(docPath, doc.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));

            Console.WriteLine($"App executable : {exePath}");
            Console.WriteLine($"Test document  : {docPath} ({blocks} blocks, {new FileInfo(docPath).Length / 1024.0:F1} KB)");
            Console.WriteLine($"Runs           : {runs}");
            Console.WriteLine();

            for (var run = 1; run <= runs; run++)
            {
                var sw = Stopwatch.StartNew();
                var psi = new ProcessStartInfo(exePath)
                {
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    CreateNoWindow = false
                };
                psi.ArgumentList.Add("--bench-startup");
                psi.ArgumentList.Add(docPath);

                using var proc = Process.Start(psi);
                if (proc is null)
                {
                    Console.Error.WriteLine("Failed to start Templnote.App.exe");
                    return 1;
                }
                var stdout = proc.StandardOutput.ReadToEnd();
                var stderr = proc.StandardError.ReadToEnd();
                proc.WaitForExit(30_000);
                sw.Stop();

                Console.WriteLine($"--- Run {run} (wall={sw.Elapsed.TotalMilliseconds:F1} ms, exit={proc.ExitCode}) ---");
                if (!string.IsNullOrWhiteSpace(stdout)) Console.WriteLine(stdout.TrimEnd());
                if (!string.IsNullOrWhiteSpace(stderr)) Console.Error.WriteLine(stderr.TrimEnd());
            }
            return 0;
        }
        finally
        {
            try { Directory.Delete(tmpDir, true); } catch { }
        }
    }

    private static string? FindAppExe()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null)
        {
            var sln = Path.Combine(dir.FullName, "Templnote.slnx");
            if (File.Exists(sln))
            {
                var release = Path.Combine(dir.FullName, "artifacts", "bin", "Templnote.App", "x64", "Release", "net10.0-windows10.0.26100.0", "Templnote.App.exe");
                if (File.Exists(release)) return release;
                var debug = Path.Combine(dir.FullName, "artifacts", "bin", "Templnote.App", "x64", "Debug", "net10.0-windows10.0.26100.0", "Templnote.App.exe");
                if (File.Exists(debug)) return debug;
            }
            dir = dir.Parent;
        }
        return null;
    }
}
