using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text.Json.Nodes;

namespace Templnote.App;

public sealed class HarnessAttachment
{
    public required string Kind { get; init; } // "image" | "video" | "file" | "folder"
    public required string Path { get; init; }
    public required string Name { get; init; }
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
    private Process? _process;
    private StreamWriter? _stdin;
    private readonly object _gate = new();
    private readonly ConcurrentDictionary<string, HarnessTaskInfo> _tasks = new();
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
    public bool IsConfigOpen { get; set; }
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
        "model_id" => ModelId,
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
            case "model_id": ModelId = value; break;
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
        CaretPos = pos - 1;
        SetActiveFieldText(cur[..(pos - 1)] + cur[pos..]);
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
        SetActiveFieldText(cur[..pos] + cur[(pos + 1)..]);
    }
    public string LastOutput { get { lock (_gate) return GetOrCreateActiveLocked().LastOutput; } }
    public string ModelId { get; set; } = string.Empty;
    public bool AutoApprove { get; set; }
    public bool HasSavedApiKey { get; private set; }

    private static string ConfigFilePath =>
        Path.Combine(Templnote.Engine.AppPaths.ConfigDirectory(), "harness-config.json");

    private static string SessionsFilePath =>
        Path.Combine(Templnote.Engine.AppPaths.ConfigDirectory(), "harness-sessions.json");

    public HarnessClient()
    {
        LoadLocalConfig();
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
            AutoApprove = obj["autoApprove"]?.GetValue<bool>() ?? false;
            HasSavedApiKey = obj["hasApiKey"]?.GetValue<bool>() ?? false;
        }
        catch { }
    }

    private void SaveLocalConfig()
    {
        try
        {
            var dir = Path.GetDirectoryName(ConfigFilePath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var obj = new JsonObject
            {
                ["modelId"] = ModelId,
                ["autoApprove"] = AutoApprove,
                ["hasApiKey"] = HasSavedApiKey
            };
            File.WriteAllText(ConfigFilePath, obj.ToJsonString());
        }
        catch { }
    }

    private void LoadSessions()
    {
        try
        {
            if (!File.Exists(SessionsFilePath)) return;
            if (JsonNode.Parse(File.ReadAllText(SessionsFilePath)) is not JsonObject root) return;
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
        }
        catch { }
    }

    private void SaveSessions()
    {
        try
        {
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
            File.WriteAllText(tmp, root.ToJsonString());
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
                target.Title = next.Length > 48 ? next[..48] : next;
                target.HasAutoTitle = true;
                target.UpdatedAtUtc = DateTime.UtcNow;
            }
            RenamingChatId = null;
            RenameChatText = string.Empty;
            ActiveInputField = IsConfigOpen ? "model_id" : "panel_prompt";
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
            ActiveInputField = IsConfigOpen ? "model_id" : "panel_prompt";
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
        ActiveInputField = IsConfigOpen ? "model_id" : "panel_prompt";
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

    public void Configure(string? apiKey, string modelId, bool autoApprove)
    {
        ModelId = modelId;
        AutoApprove = autoApprove;
        if (!string.IsNullOrWhiteSpace(apiKey)) HasSavedApiKey = true;
        SaveLocalConfig();
        Send(new JsonObject
        {
            ["method"] = "configure",
            ["params"] = new JsonObject
            {
                ["apiKey"] = apiKey ?? string.Empty,
                ["modelId"] = modelId,
                ["approvalMode"] = autoApprove ? "auto" : "ask"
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

    private static string MakeProvisionalTitle(string prompt)
    {
        var firstLine = prompt.Replace("\r\n", "\n").Split('\n', StringSplitOptions.RemoveEmptyEntries).FirstOrDefault()?.Trim() ?? "New AI chat";
        return firstLine.Length > 32 ? firstLine[..32].TrimEnd() + "..." : firstLine;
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
            _stdin?.WriteLine(payload.ToJsonString());
            _stdin?.Flush();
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
                        lock (_gate)
                        {
                            if (FindSessionLocked(chatId) is { } session)
                            {
                                session.PendingApprovalId = ev["approvalId"]?.GetValue<string>();
                                session.PendingApprovalTool = ev["tool"]?.GetValue<string>();
                            }
                        }
                        break;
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
                        HasSavedApiKey = ev["hasApiKey"]?.GetValue<bool>() ?? HasSavedApiKey;
                        SaveLocalConfig();
                        break;
                    }
                    case "status":
                    {
                        HasSavedApiKey = ev["hasApiKey"]?.GetValue<bool>() ?? HasSavedApiKey;
                        SaveLocalConfig();
                        var list = new List<string>();
                        if (ev["mcpServers"] is JsonArray arr)
                            foreach (var s in arr)
                                if (s?.GetValue<string>() is string name) list.Add(name);
                        ConnectedMcpServers = list;
                        McpToolCount = ev["mcpToolCount"]?.GetValue<int>() ?? 0;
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
