using System.Text.Json;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Harness.Automations;

public sealed class AutomationTask
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string Prompt { get; set; } = string.Empty;
    public string? TargetPath { get; set; }
    public int IntervalMinutes { get; set; } = 60;
    public bool Enabled { get; set; } = true;
    public DateTimeOffset? LastRunUtc { get; set; }

    public JsonObject ToJson() => new()
    {
        ["id"] = Id,
        ["name"] = Name,
        ["prompt"] = Prompt,
        ["targetPath"] = TargetPath,
        ["intervalMinutes"] = IntervalMinutes,
        ["enabled"] = Enabled,
        ["lastRunUtc"] = LastRunUtc?.ToString("O")
    };
}

public sealed class AutomationRunner : IDisposable
{
    private readonly string _configPath;
    private readonly Func<AutomationTask, CancellationToken, Task> _executor;
    private readonly List<AutomationTask> _tasks = new();
    private readonly object _gate = new();
    private Timer? _timer;

    public IReadOnlyList<AutomationTask> Tasks
    {
        get { lock (_gate) return _tasks.ToArray(); }
    }

    public AutomationRunner(Func<AutomationTask, CancellationToken, Task> executor, string? configPath = null)
    {
        _executor = executor;
        _configPath = string.IsNullOrWhiteSpace(configPath)
            ? Path.Combine(AppPaths.ConfigDirectory(), "automations.json")
            : configPath;
        Reload();
    }

    public void Reload()
    {
        lock (_gate)
        {
            _tasks.Clear();
            if (!File.Exists(_configPath)) return;
            try
            {
                var arr = JsonNode.Parse(File.ReadAllText(_configPath)) as JsonArray;
                if (arr is null) return;
                foreach (var item in arr)
                {
                    if (item is not JsonObject obj) continue;
                    DateTimeOffset? lastRun = null;
                    if (obj["lastRunUtc"]?.GetValue<string>() is string lr && DateTimeOffset.TryParse(lr, out var parsed))
                        lastRun = parsed;
                    _tasks.Add(new AutomationTask
                    {
                        Id = obj["id"]?.GetValue<string>() ?? Guid.NewGuid().ToString("N")[..8],
                        Name = obj["name"]?.GetValue<string>() ?? "Untitled Automation",
                        Prompt = obj["prompt"]?.GetValue<string>() ?? string.Empty,
                        TargetPath = obj["targetPath"]?.GetValue<string>(),
                        IntervalMinutes = Math.Max(1, obj["intervalMinutes"]?.GetValue<int>() ?? 60),
                        Enabled = obj["enabled"]?.GetValue<bool>() ?? true,
                        LastRunUtc = lastRun
                    });
                }
            }
            catch { }
        }
    }

    public void Start()
        => _timer ??= new Timer(_ => _ = TickAsync(), null, TimeSpan.FromSeconds(15), TimeSpan.FromSeconds(30));

    public async Task TickAsync(CancellationToken ct = default)
    {
        var now = DateTimeOffset.UtcNow;
        List<AutomationTask> due;
        lock (_gate)
        {
            due = _tasks.Where(t =>
                t.Enabled &&
                (t.LastRunUtc is null || (now - t.LastRunUtc.Value).TotalMinutes >= t.IntervalMinutes)).ToList();
        }
        foreach (var task in due)
            await RunTaskAsync(task, ct);
    }

    public async Task<bool> RunByIdAsync(string id, CancellationToken ct = default)
    {
        AutomationTask? task;
        lock (_gate) task = _tasks.FirstOrDefault(t => t.Id == id);
        if (task is null) return false;
        await RunTaskAsync(task, ct);
        return true;
    }

    private async Task RunTaskAsync(AutomationTask task, CancellationToken ct)
    {
        task.LastRunUtc = DateTimeOffset.UtcNow;
        Save();
        await _executor(task, ct);
    }

    private void Save()
    {
        lock (_gate)
        {
            var dir = Path.GetDirectoryName(Path.GetFullPath(_configPath));
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var arr = new JsonArray();
            foreach (var t in _tasks) arr.Add(t.ToJson());
            File.WriteAllText(_configPath, arr.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        }
    }

    public void Dispose() => _timer?.Dispose();
}
