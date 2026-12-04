using System.Collections.Concurrent;
using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json.Nodes;

namespace Templnote.App;

public sealed class HarnessAttachment
{
    public required string Kind { get; init; } // "image" | "video" | "file" | "folder"
    public required string Path { get; init; }
    public required string Name { get; init; }
}

public sealed class ProviderModelInfo
{
    public required string Provider { get; init; } // "openrouter" | "google"
    public required string Id { get; init; }
    public required string Name { get; init; }
    public bool Enabled { get; set; } = true;
}

public sealed class HarnessChatMessage
{
    public required string Role { get; init; } // "user" | "assistant" | "tool"
    public string Text { get; set; } = string.Empty;
    public string? Details { get; init; }
    public bool Expanded { get; set; }
    public List<HarnessAttachment> Attachments { get; init; } = new();
}

public sealed class HarnessTaskInfo
{
    public required string TaskId { get; init; }
    public string ChatId { get; init; } = "default";
    public required string Title { get; init; }
    public bool IsRunning { get; set; } = true;
}

public sealed class HarnessChatSession
{
    public required string Id { get; init; }
    public string Title { get; set; } = "New AI chat";
    public bool HasAutoTitle { get; set; }
    public bool IsPinned { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
    public List<HarnessChatMessage> Messages { get; } = new();
    public string LastOutput { get; set; } = string.Empty;
    public string DraftPrompt { get; set; } = string.Empty;
    public List<HarnessAttachment> DraftAttachments { get; } = new();
    public string? PendingApprovalId { get; set; }
    public string? PendingApprovalTool { get; set; }
    public int RunningTaskCount { get; set; }
    public bool IsRunning => RunningTaskCount > 0;
    public bool IsDone => !IsRunning && string.IsNullOrEmpty(PendingApprovalId) && Messages.Count > 0;
}

public sealed class HarnessClient : IDisposable
{
    private sealed class CompletionWaiter
    {
        public TaskCompletionSource<string> Completion { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
    }
    private Process? _process;
    private StreamWriter? _stdin;
    private readonly object _gate = new();
    private bool _sessionsLoadFailed;
    private readonly ConcurrentDictionary<string, HarnessTaskInfo> _tasks = new();
    private readonly ConcurrentDictionary<string, CompletionWaiter> _completions = new();
    private readonly List<HarnessChatSession> _sessions = new();
    private string _activeChatId = string.Empty;

    public IReadOnlyList<HarnessChatSession> Sessions
    {
        get
        {
            lock (_gate)
            {
                return _sessions
                    .OrderByDescending(s => s.IsPinned)
                    .ThenByDescending(s => s.UpdatedAtUtc)
                    .ToArray();
            }
        }
    }
    public IReadOnlyList<HarnessAttachment> ActiveAttachments
    {
        get { lock (_gate) return GetOrCreateActiveLocked().DraftAttachments.ToArray(); }
    }

    public void AddAttachments(IEnumerable<string> paths)
    {
        bool added = false;
        lock (_gate)
        {
            var session = GetOrCreateActiveLocked();
            foreach (var raw in paths)
            {
                if (string.IsNullOrWhiteSpace(raw)) continue;
                var full = Path.GetFullPath(raw.Trim());
                if (!File.Exists(full) && !Directory.Exists(full)) continue;
                if (session.DraftAttachments.Any(a => string.Equals(a.Path, full, StringComparison.OrdinalIgnoreCase)))
                    continue;
                session.DraftAttachments.Add(new HarnessAttachment
                {
                    Kind = ClassifyAttachmentKind(full),
                    Path = full,
                    Name = Path.GetFileName(full.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)) is { Length: > 0 } n ? n : full
                });
                added = true;
            }
        }
        if (added) StateChanged?.Invoke();
    }

    public void RemoveAttachment(string path)
    {
        bool removed = false;
        lock (_gate)
        {
            var session = GetOrCreateActiveLocked();
            removed = session.DraftAttachments.RemoveAll(a => string.Equals(a.Path, path, StringComparison.OrdinalIgnoreCase)) > 0;
        }
        if (removed) StateChanged?.Invoke();
    }

    private static string ClassifyAttachmentKind(string path)
    {
        if (Directory.Exists(path)) return "folder";
        var ext = Path.GetExtension(path).ToLowerInvariant();
        if (ext is ".png" or ".jpg" or ".jpeg" or ".webp" or ".bmp" or ".gif") return "image";
        if (ext is ".mp4" or ".mkv" or ".mov" or ".avi" or ".webm" or ".wmv") return "video";
        return "file";
    }
    public string ActiveChatId { get { lock (_gate) return _activeChatId; } }
    public HarnessChatSession ActiveSession { get { lock (_gate) return GetOrCreateActiveLocked(); } }
    public IReadOnlyList<HarnessChatMessage> Messages { get { lock (_gate) return GetOrCreateActiveLocked().Messages.ToArray(); } }

    public bool IsPanelOpen { get; set; }
    public bool IsInlineEditOpen { get; set; }
    public string ActiveInputField { get; set; } = "panel_prompt";
    public int CaretPos { get; set; }
    public bool SelectAll { get; set; }
    public string InlinePromptText { get; set; } = string.Empty;
    public string InlineSelectionText { get; set; } = string.Empty;
    public string PanelPromptText { get; set; } = string.Empty;
    public string ApiKeyInput { get; set; } = string.Empty;
    public string? RenamingChatId { get; set; }
    public string RenameChatText { get; set; } = string.Empty;

    public void FocusField(string field)
    {
        ActiveInputField = field;
        SelectAll = false;
        CaretPos = GetActiveFieldText().Length;
    }

    public string GetActiveFieldText() => ActiveInputField switch
    {
        "inline_prompt" => InlinePromptText,
        "panel_prompt" => PanelPromptText,
        "api_key" => ApiKeyInput,
        "rename_chat" => RenameChatText,
        _ => string.Empty
    };

    public void SetActiveFieldText(string value)
    {
        switch (ActiveInputField)
        {
            case "inline_prompt": InlinePromptText = value; break;
            case "panel_prompt": PanelPromptText = value; break;
            case "api_key": ApiKeyInput = value; break;
            case "rename_chat": RenameChatText = value; break;
        }
        CaretPos = Math.Clamp(CaretPos, 0, value.Length);
    }

    public void InsertText(string text)
    {
        if (string.IsNullOrEmpty(text)) return;
        var cur = SelectAll ? string.Empty : GetActiveFieldText();
        var pos = SelectAll ? 0 : Math.Clamp(CaretPos, 0, cur.Length);
        SelectAll = false;
        var next = cur[..pos] + text + cur[pos..];
        CaretPos = pos + text.Length;
        SetActiveFieldText(next);
    }

    public void Backspace()
    {
        if (SelectAll)
        {
            SelectAll = false;
            CaretPos = 0;
            SetActiveFieldText(string.Empty);
            return;
        }
        var cur = GetActiveFieldText();
        var pos = Math.Clamp(CaretPos, 0, cur.Length);
        if (pos == 0) return;
        var start = Templnote.Engine.TextUtil.PreviousBoundary(cur, pos);
        CaretPos = start;
        SetActiveFieldText(cur[..start] + cur[pos..]);
    }

    public void DeleteForward()
    {
        if (SelectAll)
        {
            SelectAll = false;
            CaretPos = 0;
            SetActiveFieldText(string.Empty);
            return;
        }
        var cur = GetActiveFieldText();
        var pos = Math.Clamp(CaretPos, 0, cur.Length);
        if (pos >= cur.Length) return;
        var end = Templnote.Engine.TextUtil.NextBoundary(cur, pos);
        SetActiveFieldText(cur[..pos] + cur[end..]);
    }
    public string LastOutput { get { lock (_gate) return GetOrCreateActiveLocked().LastOutput; } }
    public string ModelId { get; set; } = string.Empty;
    public string ModelProvider { get; set; } = "openrouter";
    public bool AutoApprove { get; set; }
    public bool HasOpenRouterKey { get; private set; }
    public bool HasGoogleKey { get; private set; }
    public bool HasSavedApiKey => HasOpenRouterKey || HasGoogleKey;

    private readonly Dictionary<string, List<ProviderModelInfo>> _providerModels = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, bool> _providerModelsLoading = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string?> _providerModelsError = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _disabledModels = new(StringComparer.OrdinalIgnoreCase);

    public bool IsProviderConnected(string provider) =>
        string.Equals(provider, "google", StringComparison.OrdinalIgnoreCase) ? HasGoogleKey : HasOpenRouterKey;

    public bool IsProviderLoading(string provider)
    {
        lock (_gate) return _providerModelsLoading.TryGetValue(provider, out var v) && v;
    }

    public string? GetProviderError(string provider)
    {
        lock (_gate) return _providerModelsError.TryGetValue(provider, out var v) ? v : null;
    }

    public IReadOnlyList<ProviderModelInfo> GetProviderModels(string provider)
    {
        lock (_gate) return _providerModels.TryGetValue(provider, out var list) ? list.ToArray() : Array.Empty<ProviderModelInfo>();
    }

    public IReadOnlyList<ProviderModelInfo> GetEnabledModels()
    {
        lock (_gate)
        {
            var result = new List<ProviderModelInfo>();
            foreach (var prov in new[] { "openrouter", "google" })
            {
                if (!IsProviderConnected(prov)) continue;
                if (_providerModels.TryGetValue(prov, out var list))
                {
                    foreach (var m in list)
                        if (m.Enabled) result.Add(m);
                }
            }
            return result;
        }
    }

    public string GetModelDisplayName()
    {
        if (string.IsNullOrWhiteSpace(ModelId)) return "Select model";
        lock (_gate)
        {
            if (_providerModels.TryGetValue(ModelProvider, out var list))
            {
                var match = list.FirstOrDefault(m => string.Equals(m.Id, ModelId, StringComparison.OrdinalIgnoreCase));
                if (match is not null) return match.Name;
            }
        }
        return ModelId.Contains('/') ? ModelId.Split('/')[^1] : ModelId;
    }

    private static string ConfigFilePath =>
        Path.Combine(Templnote.Engine.AppPaths.ConfigDirectory(), "harness-config.json");

    private static string ModelsCacheFilePath =>
        Path.Combine(Templnote.Engine.AppPaths.ConfigDirectory(), "harness-models.json");

    private static string SessionsFilePath =>
        Path.Combine(Templnote.Engine.AppPaths.ConfigDirectory(), "harness-sessions.json");

    public HarnessClient()
    {
        LoadLocalConfig();
        LoadModelsCache();
        LoadSessions();
        if (_sessions.Count == 0)
        {
            var initial = new HarnessChatSession { Id = Guid.NewGuid().ToString("N")[..8] };
            _sessions.Add(initial);
            _activeChatId = initial.Id;
        }
    }

    private HarnessChatSession GetOrCreateActiveLocked()
    {
        var found = _sessions.FirstOrDefault(s => s.Id == _activeChatId);
        if (found is not null) return found;
        if (_sessions.Count > 0)
        {
            _activeChatId = _sessions[0].Id;
            return _sessions[0];
        }
        var created = new HarnessChatSession { Id = Guid.NewGuid().ToString("N")[..8] };
        _sessions.Add(created);
        _activeChatId = created.Id;
        return created;
    }

    private HarnessChatSession? FindSessionLocked(string? chatId)
    {
        if (string.IsNullOrWhiteSpace(chatId)) return GetOrCreateActiveLocked();
        return _sessions.FirstOrDefault(s => s.Id == chatId);
    }

    private void LoadLocalConfig()
    {
        try
        {
            if (!File.Exists(ConfigFilePath)) return;
            if (JsonNode.Parse(File.ReadAllText(ConfigFilePath)) is not JsonObject obj) return;
            ModelId = obj["modelId"]?.GetValue<string>() ?? string.Empty;
            ModelProvider = obj["modelProvider"]?.GetValue<string>() ?? "openrouter";
            AutoApprove = obj["autoApprove"]?.GetValue<bool>() ?? false;
            HasOpenRouterKey = obj["hasOpenRouterKey"]?.GetValue<bool>() ?? (obj["hasApiKey"]?.GetValue<bool>() ?? false);
            HasGoogleKey = obj["hasGoogleKey"]?.GetValue<bool>() ?? false;
            if (obj["disabledModels"] is JsonArray dis)
            {
                foreach (var d in dis)
                    if (d?.GetValue<string>() is string k && !string.IsNullOrWhiteSpace(k))
                        _disabledModels.Add(k);
            }
        }
        catch { }
    }

    private void SaveLocalConfig()
    {
        try
        {
            var dir = Path.GetDirectoryName(ConfigFilePath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var disArr = new JsonArray();
            lock (_gate)
            {
                foreach (var k in _disabledModels) disArr.Add(k);
            }
            var obj = new JsonObject
            {
                ["modelId"] = ModelId,
                ["modelProvider"] = ModelProvider,
                ["autoApprove"] = AutoApprove,
                ["hasApiKey"] = HasSavedApiKey,
                ["hasOpenRouterKey"] = HasOpenRouterKey,
                ["hasGoogleKey"] = HasGoogleKey,
                ["disabledModels"] = disArr
            };
            File.WriteAllText(ConfigFilePath, obj.ToJsonString());
        }
        catch { }
    }

    private void LoadModelsCache()
    {
        try
        {
            if (!File.Exists(ModelsCacheFilePath)) return;
            if (JsonNode.Parse(File.ReadAllText(ModelsCacheFilePath)) is not JsonObject root) return;
            lock (_gate)
            {
                foreach (var kv in root)
                {
                    if (kv.Value is not JsonArray arr) continue;
                    var prov = kv.Key.ToLowerInvariant();
                    var list = new List<ProviderModelInfo>();
                    foreach (var m in arr)
                    {
                        var id = m?["id"]?.GetValue<string>();
                        var name = m?["name"]?.GetValue<string>();
                        if (string.IsNullOrWhiteSpace(id)) continue;
                        bool disabled = _disabledModels.Contains($"{prov}:{id}");
                        list.Add(new ProviderModelInfo
                        {
                            Provider = prov,
                            Id = id,
                            Name = string.IsNullOrWhiteSpace(name) ? id : name,
                            Enabled = !disabled
                        });
                    }
                    if (list.Count > 0)
                        _providerModels[prov] = list;
                }
            }
        }
        catch { }
    }

    private void SaveModelsCache()
    {
        try
        {
            var dir = Path.GetDirectoryName(ModelsCacheFilePath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var root = new JsonObject();
            lock (_gate)
            {
                foreach (var kv in _providerModels)
                {
                    var arr = new JsonArray();
                    foreach (var m in kv.Value)
                        arr.Add(new JsonObject { ["id"] = m.Id, ["name"] = m.Name });
                    root[kv.Key] = arr;
                }
            }
            File.WriteAllText(ModelsCacheFilePath, root.ToJsonString());
        }
        catch { }
    }

    private void LoadSessions()
    {
        try
        {
            if (!File.Exists(SessionsFilePath)) return;
            var bytes = File.ReadAllBytes(SessionsFilePath);
            byte[] plain;
            if (bytes.AsSpan().StartsWith("TNSE1"u8))
                plain = ProtectedData.Unprotect(bytes.AsSpan(5).ToArray(), null, DataProtectionScope.CurrentUser);
            else
                plain = bytes; // Legacy plaintext format; migrate on successful load.
            if (JsonNode.Parse(plain) is not JsonObject root) return;
            if (root["sessions"] is not JsonArray arr) return;
            lock (_gate)
            {
                _sessions.Clear();
                foreach (var node in arr)
                {
                    if (node is not JsonObject sObj) continue;
                    var id = sObj["id"]?.GetValue<string>();
                    if (string.IsNullOrWhiteSpace(id)) continue;
                    var session = new HarnessChatSession
                    {
                        Id = id,
                        Title = sObj["title"]?.GetValue<string>() ?? "New AI chat",
                        HasAutoTitle = sObj["hasAutoTitle"]?.GetValue<bool>() ?? false,
                        IsPinned = sObj["isPinned"]?.GetValue<bool>() ?? false,
                        UpdatedAtUtc = DateTime.TryParse(sObj["updatedAtUtc"]?.GetValue<string>(), null, System.Globalization.DateTimeStyles.RoundtripKind, out var dt)
                            ? dt
                            : DateTime.UtcNow
                    };
                    if (sObj["messages"] is JsonArray msgs)
                    {
                        foreach (var mNode in msgs)
                        {
                            if (mNode is not JsonObject mObj) continue;
                            var role = mObj["role"]?.GetValue<string>();
                            if (string.IsNullOrEmpty(role)) continue;
                            var text = mObj["text"]?.GetValue<string>() ?? string.Empty;
                            session.Messages.Add(new HarnessChatMessage
                            {
                                Role = role,
                                Text = text,
                                Details = mObj["details"]?.GetValue<string>()
                            });
                            if (role == "assistant" && !string.IsNullOrEmpty(text))
                                session.LastOutput = text;
                        }
                    }
                    _sessions.Add(session);
                }
                var savedActive = root["activeChatId"]?.GetValue<string>();
                if (!string.IsNullOrWhiteSpace(savedActive) && _sessions.Any(s => s.Id == savedActive))
                    _activeChatId = savedActive;
                else if (_sessions.Count > 0)
                    _activeChatId = _sessions[0].Id;
            }
            if (!bytes.AsSpan().StartsWith("TNSE1"u8))
                SaveSessions();
        }
        catch { _sessionsLoadFailed = true; }
    }

    private void SaveSessions()
    {
        try
        {
            if (_sessionsLoadFailed) return;
            JsonObject root;
            lock (_gate)
            {
                var arr = new JsonArray();
                foreach (var s in _sessions
                    .OrderByDescending(x => x.IsPinned)
                    .ThenByDescending(x => x.UpdatedAtUtc)
                    .Take(30))
                {
                    var msgs = new JsonArray();
                    foreach (var m in s.Messages)
                    {
                        var mObj = new JsonObject
                        {
                            ["role"] = m.Role,
                            ["text"] = m.Text
                        };
                        if (m.Details is not null) mObj["details"] = m.Details;
                        msgs.Add(mObj);
                    }
                    arr.Add(new JsonObject
                    {
                        ["id"] = s.Id,
                        ["title"] = s.Title,
                        ["hasAutoTitle"] = s.HasAutoTitle,
                        ["isPinned"] = s.IsPinned,
                        ["updatedAtUtc"] = s.UpdatedAtUtc.ToString("O"),
                        ["messages"] = msgs
                    });
                }
                root = new JsonObject
                {
                    ["activeChatId"] = _activeChatId,
                    ["sessions"] = arr
                };
            }
            var dir = Path.GetDirectoryName(SessionsFilePath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var tmp = SessionsFilePath + ".tmp";
            var plain = System.Text.Encoding.UTF8.GetBytes(root.ToJsonString());
            var encrypted = ProtectedData.Protect(plain, null, DataProtectionScope.CurrentUser);
            var output = new byte[5 + encrypted.Length];
            "TNSE1"u8.CopyTo(output);
            encrypted.CopyTo(output, 5);
            File.WriteAllBytes(tmp, output);
            File.Move(tmp, SessionsFilePath, overwrite: true);
        }
        catch { }
    }
    public string? PendingApprovalId { get { lock (_gate) return GetOrCreateActiveLocked().PendingApprovalId; } }
    public string? PendingApprovalTool { get { lock (_gate) return GetOrCreateActiveLocked().PendingApprovalTool; } }
    public IReadOnlyList<string> ConnectedMcpServers { get; private set; } = Array.Empty<string>();
    public int McpToolCount { get; private set; }

    public void ReloadMcp() => Send(new JsonObject { ["method"] = "reload_mcp", ["params"] = new JsonObject() });
    public void RunAutomation(string id) => Send(new JsonObject { ["method"] = "run_automation", ["params"] = new JsonObject { ["id"] = id } });
    public void CancelActiveChat()
    {
        var chatId = ActiveChatId;
        Send(new JsonObject { ["method"] = "cancel_task", ["params"] = new JsonObject { ["chatId"] = chatId } });
    }

    public void NewChat()
    {
        string newId;
        lock (_gate)
        {
            var current = GetOrCreateActiveLocked();
            current.DraftPrompt = PanelPromptText;
            var next = new HarnessChatSession { Id = Guid.NewGuid().ToString("N")[..8] };
            _sessions.Add(next);
            _activeChatId = next.Id;
            newId = next.Id;
            PanelPromptText = string.Empty;
            CaretPos = 0;
            SelectAll = false;
        }
        Send(new JsonObject { ["method"] = "new_chat", ["params"] = new JsonObject { ["chatId"] = newId } });
        SaveSessions();
        StateChanged?.Invoke();
    }

    public void SwitchChat(string chatId)
    {
        lock (_gate)
        {
            if (_activeChatId == chatId) return;
            var target = _sessions.FirstOrDefault(s => s.Id == chatId);
            if (target is null) return;
            var current = GetOrCreateActiveLocked();
            current.DraftPrompt = PanelPromptText;
            _activeChatId = target.Id;
            PanelPromptText = target.DraftPrompt;
            CaretPos = PanelPromptText.Length;
            SelectAll = false;
        }
        SaveSessions();
        StateChanged?.Invoke();
    }

    public void BeginRenameChat(string chatId)
    {
        lock (_gate)
        {
            var target = _sessions.FirstOrDefault(s => s.Id == chatId);
            if (target is null) return;
            RenamingChatId = chatId;
            RenameChatText = target.Title;
            ActiveInputField = "rename_chat";
            CaretPos = RenameChatText.Length;
            SelectAll = true;
        }
        StateChanged?.Invoke();
    }

    public void CommitRenameChat()
    {
        lock (_gate)
        {
            if (string.IsNullOrEmpty(RenamingChatId)) return;
            var target = _sessions.FirstOrDefault(s => s.Id == RenamingChatId);
            var next = RenameChatText.Trim();
            if (target is not null && !string.IsNullOrEmpty(next))
            {
                target.Title = Templnote.Engine.TextUtil.Truncate(next, 48);
                target.HasAutoTitle = true;
                target.UpdatedAtUtc = DateTime.UtcNow;
            }
            RenamingChatId = null;
            RenameChatText = string.Empty;
            ActiveInputField = "panel_prompt";
            CaretPos = GetActiveFieldText().Length;
            SelectAll = false;
        }
        SaveSessions();
        StateChanged?.Invoke();
    }

    public void CancelRenameChat()
    {
        lock (_gate)
        {
            if (string.IsNullOrEmpty(RenamingChatId)) return;
            RenamingChatId = null;
            RenameChatText = string.Empty;
            ActiveInputField = "panel_prompt";
            CaretPos = GetActiveFieldText().Length;
            SelectAll = false;
        }
        StateChanged?.Invoke();
    }

    public void TogglePinChat(string chatId)
    {
        lock (_gate)
        {
            var target = _sessions.FirstOrDefault(s => s.Id == chatId);
            if (target is null) return;
            target.IsPinned = !target.IsPinned;
        }
        SaveSessions();
        StateChanged?.Invoke();
    }

    public void CloseChat(string chatId)
    {
        bool resetOnly = false;
        lock (_gate)
        {
            var idx = _sessions.FindIndex(s => s.Id == chatId);
            if (idx < 0) return;
            if (_sessions.Count == 1)
            {
                var only = _sessions[0];
                only.Title = "New AI chat";
                only.HasAutoTitle = false;
                only.Messages.Clear();
                only.LastOutput = string.Empty;
                only.DraftPrompt = string.Empty;
                only.PendingApprovalId = null;
                only.PendingApprovalTool = null;
                PanelPromptText = string.Empty;
                CaretPos = 0;
                SelectAll = false;
                resetOnly = true;
            }
            else
            {
                _sessions.RemoveAt(idx);
                if (_activeChatId == chatId)
                {
                    var next = _sessions[Math.Clamp(idx - 1, 0, _sessions.Count - 1)];
                    _activeChatId = next.Id;
                    PanelPromptText = next.DraftPrompt;
                    CaretPos = PanelPromptText.Length;
                    SelectAll = false;
                }
            }
        }
        Send(new JsonObject
        {
            ["method"] = resetOnly ? "new_chat" : "delete_chat",
            ["params"] = new JsonObject { ["chatId"] = chatId }
        });
        SaveSessions();
        StateChanged?.Invoke();
    }

    public void OpenInlineAi(string? selection = null)
    {
        IsPanelOpen = false;
        IsInlineEditOpen = true;
        InlineSelectionText = selection ?? string.Empty;
        ActiveInputField = "inline_prompt";
        StateChanged?.Invoke();
    }

    public void ToggleInlineAi(string? selection = null)
    {
        if (IsInlineEditOpen) CloseAi();
        else OpenInlineAi(selection);
    }

    public void OpenSidePanel()
    {
        IsInlineEditOpen = false;
        IsPanelOpen = true;
        ActiveInputField = "panel_prompt";
        StateChanged?.Invoke();
    }

    public void ToggleSidePanel()
    {
        if (IsPanelOpen) CloseAi();
        else OpenSidePanel();
    }

    public void CloseAi()
    {
        IsPanelOpen = false;
        IsInlineEditOpen = false;
        StateChanged?.Invoke();
    }

    public IReadOnlyCollection<HarnessTaskInfo> ActiveTasks => _tasks.Values.Where(t => t.IsRunning).ToArray();
    public event Action? StateChanged;
    public event Action<string>? ApprovalRequested;

    public void EnsureStarted()
    {
        lock (_gate)
        {
            if (_process is { HasExited: false }) return;
            var exePath = Path.Combine(AppContext.BaseDirectory, "Templnote.Harness.exe");
            var psi = File.Exists(exePath)
                ? new ProcessStartInfo(exePath)
                : new ProcessStartInfo("dotnet", "run --project templnote-harness/Templnote.Harness/Templnote.Harness.csproj");
            psi.UseShellExecute = false;
            psi.RedirectStandardInput = true;
            psi.RedirectStandardOutput = true;
            psi.CreateNoWindow = true;

            _process = Process.Start(psi);
            if (_process is null) return;
            _stdin = _process.StandardInput;
            _ = Task.Run(() => ReadLoopAsync(_process.StandardOutput));
        }
        // Sync persisted ModelId & ApprovalMode to the daemon on startup.
        SendRaw(new JsonObject
        {
            ["method"] = "configure",
            ["params"] = new JsonObject
            {
                ["apiKey"] = string.Empty,
                ["modelId"] = ModelId,
                ["modelProvider"] = ModelProvider,
                ["approvalMode"] = AutoApprove ? "auto" : "ask"
            }
        });

        // Sync restored session histories to the daemon so continued chats retain context.
        JsonArray restoredChats;
        lock (_gate)
        {
            restoredChats = new JsonArray();
            foreach (var s in _sessions)
            {
                if (s.Messages.Count == 0) continue;
                var hist = new JsonArray();
                foreach (var m in s.Messages)
                {
                    if (m.Role is "user" or "assistant" && !string.IsNullOrWhiteSpace(m.Text))
                        hist.Add(new JsonObject { ["role"] = m.Role, ["content"] = m.Text });
                }
                if (hist.Count > 0)
                    restoredChats.Add(new JsonObject { ["chatId"] = s.Id, ["history"] = hist });
            }
        }
        if (restoredChats.Count > 0)
        {
            SendRaw(new JsonObject
            {
                ["method"] = "restore_chats",
                ["params"] = new JsonObject { ["chats"] = restoredChats }
            });
        }
    }

    public void SetApprovalMode(bool autoApprove)
    {
        AutoApprove = autoApprove;
        SaveLocalConfig();
        Send(new JsonObject
        {
            ["method"] = "configure",
            ["params"] = new JsonObject
            {
                ["modelId"] = ModelId,
                ["modelProvider"] = ModelProvider,
                ["approvalMode"] = autoApprove ? "auto" : "ask"
            }
        });
    }

    public void ConnectProvider(string provider, string apiKey)
    {
        var prov = provider.ToLowerInvariant();
        if (string.IsNullOrWhiteSpace(apiKey)) return;
        if (prov == "google") HasGoogleKey = true;
        else HasOpenRouterKey = true;
        lock (_gate)
        {
            _providerModelsLoading[prov] = true;
            _providerModelsError[prov] = null;
        }
        SaveLocalConfig();
        Send(new JsonObject
        {
            ["method"] = "configure",
            ["params"] = new JsonObject
            {
                ["provider"] = prov,
                ["apiKey"] = apiKey.Trim(),
                ["modelId"] = ModelId,
                ["modelProvider"] = ModelProvider,
                ["approvalMode"] = AutoApprove ? "auto" : "ask"
            }
        });
    }

    public void DisconnectProvider(string provider)
    {
        var prov = provider.ToLowerInvariant();
        if (prov == "google") HasGoogleKey = false;
        else HasOpenRouterKey = false;
        lock (_gate)
        {
            _providerModels.Remove(prov);
            _providerModelsLoading.Remove(prov);
            _providerModelsError.Remove(prov);
        }
        if (string.Equals(ModelProvider, prov, StringComparison.OrdinalIgnoreCase))
        {
            var next = GetEnabledModels().FirstOrDefault();
            ModelProvider = next?.Provider ?? "openrouter";
            ModelId = next?.Id ?? string.Empty;
        }
        SaveLocalConfig();
        SaveModelsCache();
        Send(new JsonObject
        {
            ["method"] = "configure",
            ["params"] = new JsonObject
            {
                ["clearProvider"] = prov,
                ["modelId"] = ModelId,
                ["modelProvider"] = ModelProvider,
                ["approvalMode"] = AutoApprove ? "auto" : "ask"
            }
        });
    }

    public void FetchModels(string provider)
    {
        var prov = provider.ToLowerInvariant();
        lock (_gate)
        {
            _providerModelsLoading[prov] = true;
            _providerModelsError[prov] = null;
        }
        Send(new JsonObject
        {
            ["method"] = "fetch_models",
            ["params"] = new JsonObject { ["provider"] = prov }
        });
    }

    public void ToggleModelEnabled(string provider, string modelId)
    {
        var prov = provider.ToLowerInvariant();
        var key = $"{prov}:{modelId}";
        lock (_gate)
        {
            if (_providerModels.TryGetValue(prov, out var list))
            {
                var item = list.FirstOrDefault(m => string.Equals(m.Id, modelId, StringComparison.OrdinalIgnoreCase));
                if (item is not null)
                {
                    item.Enabled = !item.Enabled;
                    if (item.Enabled) _disabledModels.Remove(key);
                    else _disabledModels.Add(key);
                }
            }
        }
        SaveLocalConfig();
    }

    public void SelectModel(string provider, string modelId)
    {
        ModelProvider = provider.ToLowerInvariant();
        ModelId = modelId;
        SaveLocalConfig();
        Send(new JsonObject
        {
            ["method"] = "configure",
            ["params"] = new JsonObject
            {
                ["modelId"] = ModelId,
                ["modelProvider"] = ModelProvider,
                ["approvalMode"] = AutoApprove ? "auto" : "ask"
            }
        });
    }

    public void RunPrompt(string prompt, string? selection = null)
    {
        List<HarnessAttachment> attachments;
        lock (_gate)
        {
            var s = GetOrCreateActiveLocked();
            if (string.IsNullOrWhiteSpace(prompt) && s.DraftAttachments.Count == 0) return;
            attachments = s.DraftAttachments.ToList();
            s.DraftAttachments.Clear();
        }
        var effectivePrompt = string.IsNullOrWhiteSpace(prompt) ? "Analyze the attached files." : prompt;
        EnsureStarted();
        string chatId;
        lock (_gate)
        {
            var session = GetOrCreateActiveLocked();
            chatId = session.Id;
            session.LastOutput = string.Empty;
            session.UpdatedAtUtc = DateTime.UtcNow;
            if (!session.HasAutoTitle && session.Title == "New AI chat")
                session.Title = MakeProvisionalTitle(effectivePrompt);
            session.Messages.Add(new HarnessChatMessage { Role = "user", Text = effectivePrompt, Attachments = attachments });
            session.Messages.Add(new HarnessChatMessage { Role = "assistant", Text = string.Empty });
            session.RunningTaskCount++;
        }
        var taskId = Guid.NewGuid().ToString("N")[..8];
        _tasks[taskId] = new HarnessTaskInfo { TaskId = taskId, ChatId = chatId, Title = MakeProvisionalTitle(effectivePrompt) };
        SaveSessions();
        StateChanged?.Invoke();

        var attArr = new JsonArray();
        foreach (var a in attachments)
            attArr.Add(new JsonObject { ["kind"] = a.Kind, ["path"] = a.Path, ["name"] = a.Name });

        Send(new JsonObject
        {
            ["method"] = "run_prompt",
            ["params"] = new JsonObject
            {
                ["chatId"] = chatId,
                ["taskId"] = taskId,
                ["prompt"] = effectivePrompt,
                ["selection"] = selection,
                ["attachments"] = attArr
            }
        });
    }

    public async Task<string> CompleteTextAsync(string prompt, CancellationToken cancellationToken = default)
    {
        if (string.IsNullOrWhiteSpace(prompt)) return string.Empty;
        EnsureStarted();
        var requestId = Guid.NewGuid().ToString("N");
        var waiter = new CompletionWaiter();
        _completions[requestId] = waiter;
        Send(new JsonObject
        {
            ["method"] = "complete_text",
            ["params"] = new JsonObject
            {
                ["requestId"] = requestId,
                ["prompt"] = prompt
            }
        });
        using var registration = cancellationToken.Register(() => waiter.Completion.TrySetCanceled(cancellationToken));
        try
        {
            return await waiter.Completion.Task.WaitAsync(TimeSpan.FromMinutes(2), cancellationToken);
        }
        finally
        {
            _completions.TryRemove(requestId, out _);
        }
    }

    private static string MakeProvisionalTitle(string prompt)
    {
        var firstLine = prompt.Replace("\r\n", "\n").Split('\n', StringSplitOptions.RemoveEmptyEntries).FirstOrDefault()?.Trim() ?? "New AI chat";
        return firstLine.Length > 32
            ? Templnote.Engine.TextUtil.Truncate(firstLine, 32).TrimEnd() + "..."
            : firstLine;
    }

    public void RespondApproval(bool approved)
    {
        string? id;
        lock (_gate)
        {
            var session = GetOrCreateActiveLocked();
            id = session.PendingApprovalId;
            if (string.IsNullOrEmpty(id)) return;
            session.PendingApprovalId = null;
            session.PendingApprovalTool = null;
        }
        StateChanged?.Invoke();
        Send(new JsonObject
        {
            ["method"] = "approve",
            ["params"] = new JsonObject { ["approvalId"] = id, ["approved"] = approved }
        });
    }

    private void Send(JsonObject payload)
    {
        EnsureStarted();
        SendRaw(payload);
    }

    private void SendRaw(JsonObject payload)
    {
        lock (_gate)
        {
            try
            {
                _stdin?.WriteLine(payload.ToJsonString());
                _stdin?.Flush();
            }
            catch (IOException) { }
            catch (ObjectDisposedException) { }
        }
    }

    private async Task ReadLoopAsync(StreamReader reader)
    {
        try
        {
            while (await reader.ReadLineAsync() is { } line)
            {
                if (JsonNode.Parse(line) is not JsonObject ev) continue;
                var type = ev["event"]?.GetValue<string>();
                var taskId = ev["taskId"]?.GetValue<string>();
                var chatId = ev["chatId"]?.GetValue<string>();
                switch (type)
                {
                    case "text_delta":
                    {
                        var delta = ev["text"]?.GetValue<string>() ?? string.Empty;
                        lock (_gate)
                        {
                            if (FindSessionLocked(chatId) is { } session)
                            {
                                session.LastOutput += delta;
                                if (session.Messages.LastOrDefault() is { Role: "assistant" } last)
                                    last.Text += delta;
                                else
                                    session.Messages.Add(new HarnessChatMessage { Role = "assistant", Text = delta });
                            }
                        }
                        break;
                    }
                    case "tool_call":
                    {
                        var tool = ev["tool"]?.GetValue<string>() ?? "tool";
                        var details = ev["arguments"]?.GetValue<string>();
                        lock (_gate)
                        {
                            if (FindSessionLocked(chatId) is { } session)
                            {
                                session.Messages.Add(new HarnessChatMessage { Role = "tool", Text = tool, Details = details });
                                session.Messages.Add(new HarnessChatMessage { Role = "assistant", Text = string.Empty });
                            }
                        }
                        break;
                    }
                    case "approval_required":
                    {
                        var toolName = ev["tool"]?.GetValue<string>() ?? "tool";
                        lock (_gate)
                        {
                            if (FindSessionLocked(chatId) is { } session)
                            {
                                session.PendingApprovalId = ev["approvalId"]?.GetValue<string>();
                                session.PendingApprovalTool = toolName;
                            }
                        }
                        ApprovalRequested?.Invoke(toolName);
                        break;
                    }
                    case "chat_title":
                    {
                        var title = ev["title"]?.GetValue<string>();
                        if (!string.IsNullOrWhiteSpace(title))
                        {
                            lock (_gate)
                            {
                                if (FindSessionLocked(chatId) is { } session)
                                {
                                    session.Title = title.Trim();
                                    session.HasAutoTitle = true;
                                }
                            }
                            SaveSessions();
                        }
                        break;
                    }
                    case "configured":
                    {
                        HasOpenRouterKey = ev["hasOpenRouterKey"]?.GetValue<bool>() ?? (ev["hasApiKey"]?.GetValue<bool>() ?? HasOpenRouterKey);
                        HasGoogleKey = ev["hasGoogleKey"]?.GetValue<bool>() ?? HasGoogleKey;
                        SaveLocalConfig();
                        break;
                    }
                    case "status":
                    {
                        HasOpenRouterKey = ev["hasOpenRouterKey"]?.GetValue<bool>() ?? (ev["hasApiKey"]?.GetValue<bool>() ?? HasOpenRouterKey);
                        HasGoogleKey = ev["hasGoogleKey"]?.GetValue<bool>() ?? HasGoogleKey;
                        SaveLocalConfig();
                        var list = new List<string>();
                        if (ev["mcpServers"] is JsonArray arr)
                            foreach (var s in arr)
                                if (s?.GetValue<string>() is string name) list.Add(name);
                        ConnectedMcpServers = list;
                        McpToolCount = ev["mcpToolCount"]?.GetValue<int>() ?? 0;
                        if (HasOpenRouterKey && GetProviderModels("openrouter").Count == 0 && !IsProviderLoading("openrouter"))
                            FetchModels("openrouter");
                        if (HasGoogleKey && GetProviderModels("google").Count == 0 && !IsProviderLoading("google"))
                            FetchModels("google");
                        break;
                    }
                    case "provider_models":
                    {
                        var prov = (ev["provider"]?.GetValue<string>() ?? "openrouter").ToLowerInvariant();
                        var err = ev["error"]?.GetValue<string>();
                        var models = new List<ProviderModelInfo>();
                        if (ev["models"] is JsonArray mArr)
                        {
                            foreach (var m in mArr)
                            {
                                var id = m?["id"]?.GetValue<string>();
                                var name = m?["name"]?.GetValue<string>();
                                if (string.IsNullOrWhiteSpace(id)) continue;
                                lock (_gate)
                                {
                                    bool disabled = _disabledModels.Contains($"{prov}:{id}");
                                    models.Add(new ProviderModelInfo
                                    {
                                        Provider = prov,
                                        Id = id,
                                        Name = string.IsNullOrWhiteSpace(name) ? id : name,
                                        Enabled = !disabled
                                    });
                                }
                            }
                        }
                        lock (_gate)
                        {
                            if (string.IsNullOrWhiteSpace(err) || models.Count > 0)
                                _providerModels[prov] = models;
                            _providerModelsLoading[prov] = false;
                            _providerModelsError[prov] = err;
                        }
                        if (string.IsNullOrWhiteSpace(err) || models.Count > 0)
                            SaveModelsCache();
                        if (string.IsNullOrWhiteSpace(ModelId) && models.FirstOrDefault(m => m.Enabled) is { } firstEnabled)
                            SelectModel(firstEnabled.Provider, firstEnabled.Id);
                        break;
                    }
                    case "text_completion":
                    {
                        var requestId = ev["requestId"]?.GetValue<string>();
                        if (requestId is not null && _completions.TryGetValue(requestId, out var waiter))
                        {
                            var error = ev["error"]?.GetValue<string>();
                            if (!string.IsNullOrWhiteSpace(error))
                                waiter.Completion.TrySetException(new InvalidOperationException(error));
                            else
                                waiter.Completion.TrySetResult(ev["text"]?.GetValue<string>() ?? string.Empty);
                        }
                        break;
                    }
                    case "task_done":
                    case "task_error":
                        if (taskId is not null && _tasks.TryGetValue(taskId, out var info))
                            info.IsRunning = false;
                        lock (_gate)
                        {
                            if (FindSessionLocked(chatId) is { } session)
                            {
                                session.RunningTaskCount = Math.Max(0, session.RunningTaskCount - 1);
                                if (type == "task_error")
                                {
                                    var errText = "\n[Error] " + (ev["error"]?.GetValue<string>() ?? "unknown");
                                    session.LastOutput += errText;
                                    if (session.Messages.LastOrDefault() is { Role: "assistant" } last)
                                        last.Text += errText;
                                    else
                                        session.Messages.Add(new HarnessChatMessage { Role = "assistant", Text = errText.TrimStart() });
                                }
                                session.UpdatedAtUtc = DateTime.UtcNow;
                            }
                        }
                        SaveSessions();
                        break;
                }
                StateChanged?.Invoke();
            }
        }
        catch { }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            try { if (_process is { HasExited: false }) _process.Kill(); } catch { }
            _process?.Dispose();
            _process = null;
        }
    }
}
