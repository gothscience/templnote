using System.Collections.Concurrent;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Harness.Mcp;
using Templnote.Harness.Providers;
using Templnote.Harness.Secrets;
using Templnote.Harness.Skills;

namespace Templnote.Harness;

public enum ApprovalMode
{
    AutoApprove,
    AskBeforeEditing
}

public sealed class HarnessAgent
{
    private sealed class ChatSessionState
    {
        public readonly object Gate = new();
        public readonly JsonArray History = new();
        public bool TitleGenerated;
    }

    private readonly OpenRouterClient _client;
    private readonly GeminiClient _gemini;
    private readonly Func<string, JsonObject, CancellationToken, Task<JsonObject>> _toolExecutor;
    private readonly McpClientManager? _mcp;
    private readonly ConcurrentDictionary<string, TaskCompletionSource<bool>> _pendingApprovals = new();
    private readonly ConcurrentDictionary<string, ChatSessionState> _sessions = new();

    public string ModelId { get; set; } = string.Empty;
    public string ModelProvider { get; set; } = "openrouter";
    public ApprovalMode ApprovalMode { get; set; } = ApprovalMode.AskBeforeEditing;

    public void ResetChat(string? chatId = null)
    {
        var id = string.IsNullOrWhiteSpace(chatId) ? "default" : chatId;
        if (_sessions.TryGetValue(id, out var session))
        {
            lock (session.Gate)
            {
                session.History.Clear();
                session.TitleGenerated = false;
            }
        }
    }

    public void DeleteChat(string chatId)
    {
        if (!string.IsNullOrWhiteSpace(chatId))
            _sessions.TryRemove(chatId, out _);
    }

    public void RestoreChat(string chatId, JsonArray history)
    {
        if (string.IsNullOrWhiteSpace(chatId)) return;
        var session = _sessions.GetOrAdd(chatId, _ => new ChatSessionState());
        lock (session.Gate)
        {
            if (session.History.Count > 0) return;
            foreach (var item in history)
                if (item is not null) session.History.Add(item.DeepClone());
            if (session.History.Count > 0)
                session.TitleGenerated = true;
        }
    }

    public HarnessAgent(
        ISecretVault vault,
        Func<string, JsonObject, CancellationToken, Task<JsonObject>> toolExecutor,
        HttpClient? httpClient = null,
        McpClientManager? mcp = null)
    {
        _client = new OpenRouterClient(vault, httpClient);
        _gemini = new GeminiClient(vault, httpClient);
        _toolExecutor = toolExecutor;
        _mcp = mcp;
    }

    public Task<(List<(string Id, string Name)> Models, string? Error)> FetchProviderModelsAsync(string provider, CancellationToken ct = default)
        => string.Equals(provider, "google", StringComparison.OrdinalIgnoreCase)
            ? _gemini.FetchModelsAsync(ct)
            : _client.FetchModelsAsync(ct);

    private IAsyncEnumerable<OpenRouterStreamEvent> StreamActiveAsync(JsonArray messages, JsonArray? tools, CancellationToken ct)
        => string.Equals(ModelProvider, "google", StringComparison.OrdinalIgnoreCase)
            ? _gemini.StreamChatAsync(ModelId, messages, tools, ct)
            : _client.StreamChatAsync(ModelId, messages, tools, ct);

    public Task<(string Text, string? Error)> CompleteTextAsync(string prompt, CancellationToken ct = default)
        => string.Equals(ModelProvider, "google", StringComparison.OrdinalIgnoreCase)
            ? _gemini.CompleteAsync(ModelId, prompt, ct)
            : _client.CompleteAsync(ModelId, prompt, ct);

    public void ResolveApproval(string approvalId, bool approved)
    {
        if (_pendingApprovals.TryRemove(approvalId, out var tcs))
            tcs.TrySetResult(approved);
    }

    public Task RunTurnAsync(
        string taskId,
        string userPrompt,
        string? selectionContext,
        Action<JsonObject> emitEvent,
        CancellationToken ct = default)
        => RunTurnAsync("default", taskId, userPrompt, selectionContext, emitEvent, ct);

    public async Task RunTurnAsync(
        string chatId,
        string taskId,
        string userPrompt,
        string? selectionContext,
        Action<JsonObject> emitEvent,
        CancellationToken ct = default,
        JsonArray? attachments = null)
    {
        chatId = string.IsNullOrWhiteSpace(chatId) ? "default" : chatId;
        void EmitWithChat(JsonObject ev)
        {
            ev["chatId"] = chatId;
            emitEvent(ev);
        }

        if (string.IsNullOrWhiteSpace(ModelId))
        {
            EmitWithChat(new JsonObject { ["event"] = "task_error", ["taskId"] = taskId, ["error"] = "No model selected. Connect a provider and enable a model in Settings." });
            return;
        }
        EmitWithChat(new JsonObject { ["event"] = "task_started", ["taskId"] = taskId, ["title"] = Truncate(userPrompt, 48) });

        var session = _sessions.GetOrAdd(chatId, _ => new ChatSessionState());
        var skillsList = string.Join(", ", SkillManager.ListSkills().Select(s => $"{s.Name} ({s.Description})"));
        var activeCtx = await TryGetActiveContextSummaryAsync(ct);
        var systemContent = new StringBuilder();
        systemContent.AppendLine("You are Templnote's AI assistant. You help users read, write, organize, and edit notes in their Templnote vault.");
        systemContent.AppendLine("Rules:");
        systemContent.AppendLine("- Read before editing: use `read_document` (returns clean Markdown + block IDs) or `read_active_context` before modifying a note.");
        systemContent.AppendLine("- Prefer `edit_blocks` for targeted updates (replace_block, insert_after, insert_before, delete_block, replace_range) instead of rewriting the whole note.");
        systemContent.AppendLine("- Use `write_markdown` when creating/replacing/appending full note content; both Markdown and HTML are accepted and normalized automatically.");
        systemContent.AppendLine("- After editing a note, summarize your changes concisely in chat—do not echo the entire note back.");
        if (!string.IsNullOrWhiteSpace(skillsList))
            systemContent.AppendLine($"- Available skills (call `load_skill` when relevant): {skillsList}");
        if (!string.IsNullOrWhiteSpace(activeCtx))
            systemContent.AppendLine($"- Active open note: {activeCtx}");

        var messages = new JsonArray
        {
            new JsonObject
            {
                ["role"] = "system",
                ["content"] = systemContent.ToString().TrimEnd()
            }
        };

        var fullPrompt = string.IsNullOrWhiteSpace(selectionContext)
            ? userPrompt
            : $"Selected text:\n```\n{selectionContext}\n```\n\nInstruction: {userPrompt}";
        var (turnUserContent, historySummary) = await BuildUserMessageWithAttachmentsAsync(fullPrompt, attachments, ct);

        bool shouldGenerateTitle;
        lock (session.Gate)
        {
            shouldGenerateTitle = !session.TitleGenerated && session.History.Count == 0;
            if (shouldGenerateTitle) session.TitleGenerated = true;
            foreach (var h in session.History)
                if (h is not null) messages.Add(h.DeepClone());
            session.History.Add(new JsonObject { ["role"] = "user", ["content"] = historySummary });
        }
        messages.Add(new JsonObject { ["role"] = "user", ["content"] = turnUserContent });

        if (shouldGenerateTitle)
            _ = Task.Run(() => GenerateTitleAsync(chatId, userPrompt, emitEvent, ct), ct);

        var tools = BuildToolSchemas();
        var toolSummaryBuf = new List<string>();
        const int maxSteps = 20;

        try
        {
            for (var step = 0; step < maxSteps; step++)
            {
                ct.ThrowIfCancellationRequested();
                var textBuf = new StringBuilder();
                var toolCalls = new Dictionary<int, (string Id, string Name, StringBuilder Args)>();
                string? streamError = null;

                await foreach (var ev in StreamActiveAsync(messages, tools, ct))
                {
                    if (ev.Error is not null)
                    {
                        streamError = ev.Error;
                        break;
                    }
                    if (ev.TextDelta is not null)
                    {
                        textBuf.Append(ev.TextDelta);
                        EmitWithChat(new JsonObject { ["event"] = "text_delta", ["taskId"] = taskId, ["text"] = ev.TextDelta });
                    }
                    if (ev.ToolCall is { } tc)
                    {
                        if (!toolCalls.TryGetValue(tc.Index, out var entry))
                            entry = (tc.Id ?? $"call_{tc.Index}", tc.Name ?? string.Empty, new StringBuilder());
                        if (!string.IsNullOrEmpty(tc.Id)) entry.Id = tc.Id;
                        if (!string.IsNullOrEmpty(tc.Name)) entry.Name = tc.Name;
                        if (!string.IsNullOrEmpty(tc.ArgumentsDelta)) entry.Args.Append(tc.ArgumentsDelta);
                        toolCalls[tc.Index] = entry;
                    }
                }

                if (streamError is not null)
                {
                    EmitWithChat(new JsonObject { ["event"] = "task_error", ["taskId"] = taskId, ["error"] = streamError });
                    return;
                }

                if (toolCalls.Count == 0)
                {
                    SaveAssistantTurnToHistory(session, toolSummaryBuf, textBuf.ToString());
                    EmitWithChat(new JsonObject { ["event"] = "task_done", ["taskId"] = taskId });
                    return;
                }

                var assistantMsg = new JsonObject
                {
                    ["role"] = "assistant",
                    ["content"] = textBuf.Length > 0 ? textBuf.ToString() : null
                };
                var tcArray = new JsonArray();
                foreach (var (_, tc) in toolCalls.OrderBy(k => k.Key))
                {
                    tcArray.Add(new JsonObject
                    {
                        ["id"] = tc.Id,
                        ["type"] = "function",
                        ["function"] = new JsonObject { ["name"] = tc.Name, ["arguments"] = tc.Args.ToString() }
                    });
                }
                assistantMsg["tool_calls"] = tcArray;
                messages.Add(assistantMsg);

                foreach (var (_, tc) in toolCalls.OrderBy(k => k.Key))
                {
                    ct.ThrowIfCancellationRequested();
                    var argsObj = TryParseJsonObject(tc.Args.ToString());
                    if (ApprovalMode == ApprovalMode.AskBeforeEditing && IsMutatingTool(tc.Name))
                    {
                        var approvalId = Guid.NewGuid().ToString("N")[..8];
                        var tcs = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
                        _pendingApprovals[approvalId] = tcs;
                        EmitWithChat(new JsonObject
                        {
                            ["event"] = "approval_required",
                            ["taskId"] = taskId,
                            ["approvalId"] = approvalId,
                            ["tool"] = tc.Name,
                            ["arguments"] = argsObj.DeepClone()
                        });

                        using var reg = ct.Register(() => tcs.TrySetCanceled(ct));
                        bool approved;
                        try
                        {
                            approved = await tcs.Task;
                        }
                        finally
                        {
                            _pendingApprovals.TryRemove(approvalId, out _);
                        }
                        if (!approved)
                        {
                            messages.Add(new JsonObject
                            {
                                ["role"] = "tool",
                                ["tool_call_id"] = tc.Id,
                                ["content"] = "{\"error\":\"User declined this edit.\"}"
                            });
                            toolSummaryBuf.Add($"{tc.Name}(declined)");
                            continue;
                        }
                    }

                    EmitWithChat(new JsonObject
                    {
                        ["event"] = "tool_call",
                        ["taskId"] = taskId,
                        ["tool"] = tc.Name,
                        ["arguments"] = argsObj.ToJsonString()
                    });
                    var result = _mcp is not null && _mcp.TryGetTool(tc.Name, out _)
                        ? await _mcp.CallToolAsync(tc.Name, argsObj, ct)
                        : await _toolExecutor(tc.Name, argsObj, ct);
                    var rawResult = TruncateToolOutput(result.ToJsonString(), 12000);
                    toolSummaryBuf.Add($"{tc.Name} -> {Truncate(rawResult, 160)}");
                    messages.Add(new JsonObject
                    {
                        ["role"] = "tool",
                        ["tool_call_id"] = tc.Id,
                        ["content"] = rawResult
                    });
                }
            }

            // Reached maxSteps: run one final no-tools wrap-up turn so the user gets a summary.
            messages.Add(new JsonObject
            {
                ["role"] = "user",
                ["content"] = "Step limit reached. Briefly summarize what you completed and any remaining work."
            });
            var wrapBuf = new StringBuilder();
            await foreach (var ev in StreamActiveAsync(messages, new JsonArray(), ct))
            {
                if (ev.Error is not null) break;
                if (ev.TextDelta is not null)
                {
                    wrapBuf.Append(ev.TextDelta);
                    EmitWithChat(new JsonObject { ["event"] = "text_delta", ["taskId"] = taskId, ["text"] = ev.TextDelta });
                }
            }
            SaveAssistantTurnToHistory(session, toolSummaryBuf, wrapBuf.ToString());
            EmitWithChat(new JsonObject { ["event"] = "task_done", ["taskId"] = taskId });
        }
        catch (OperationCanceledException)
        {
            EmitWithChat(new JsonObject { ["event"] = "text_delta", ["taskId"] = taskId, ["text"] = "\n\n[Stopped]" });
            EmitWithChat(new JsonObject { ["event"] = "task_done", ["taskId"] = taskId });
        }
    }

    private async Task<string?> TryGetActiveContextSummaryAsync(CancellationToken ct)
    {
        try
        {
            var res = await _toolExecutor("read_active_context", new JsonObject(), ct);
            if (res["open"]?.GetValue<bool>() != true) return null;
            var path = res["path"]?.GetValue<string>();
            if (string.IsNullOrWhiteSpace(path)) return null;
            var rev = res["revision"]?.ToJsonString() ?? "?";
            var count = res["blocks"] is JsonArray arr ? arr.Count : 0;
            return $"{Path.GetFileNameWithoutExtension(path)} ({path}, revision {rev}, {count} blocks)";
        }
        catch
        {
            return null;
        }
    }

    private static void SaveAssistantTurnToHistory(ChatSessionState session, List<string> toolSummaries, string assistantText)
    {
        var combined = new StringBuilder();
        if (toolSummaries.Count > 0)
        {
            combined.Append("[Tools used: ");
            combined.Append(string.Join("; ", toolSummaries.Take(8)));
            combined.AppendLine("]");
        }
        if (!string.IsNullOrWhiteSpace(assistantText))
            combined.Append(assistantText);
        if (combined.Length == 0) return;

        lock (session.Gate)
            session.History.Add(new JsonObject { ["role"] = "assistant", ["content"] = combined.ToString() });
    }

    private static string TruncateToolOutput(string s, int maxChars)
        => s.Length <= maxChars ? s : s[..maxChars] + $"... [truncated {s.Length - maxChars} chars]";

    private static async Task<(JsonNode Content, string HistorySummary)> BuildUserMessageWithAttachmentsAsync(
        string prompt, JsonArray? attachments, CancellationToken ct)
    {
        if (attachments is null || attachments.Count == 0)
            return (JsonValue.Create(prompt)!, prompt);

        var textSb = new StringBuilder(prompt);
        textSb.AppendLine();
        var summarySb = new StringBuilder(prompt);
        summarySb.Append(" [Attachments: ");
        var imageParts = new List<JsonObject>();
        var names = new List<string>();

        foreach (var node in attachments)
        {
            if (node is not JsonObject att) continue;
            var kind = att["kind"]?.GetValue<string>() ?? "file";
            var path = att["path"]?.GetValue<string>() ?? string.Empty;
            var name = att["name"]?.GetValue<string>() ?? Path.GetFileName(path);
            if (string.IsNullOrWhiteSpace(path)) continue;
            names.Add($"{name} ({kind})");

            if (kind == "image" && File.Exists(path))
            {
                textSb.AppendLine($"\n[Attached image: {name} | path: {path}]");
                try
                {
                    var fi = new FileInfo(path);
                    if (fi.Length <= 10 * 1024 * 1024)
                    {
                        var mime = Path.GetExtension(path).ToLowerInvariant() switch
                        {
                            ".png" => "image/png",
                            ".webp" => "image/webp",
                            ".gif" => "image/gif",
                            ".bmp" => "image/bmp",
                            _ => "image/jpeg"
                        };
                        var b64 = Convert.ToBase64String(await File.ReadAllBytesAsync(path, ct));
                        imageParts.Add(new JsonObject
                        {
                            ["type"] = "image_url",
                            ["image_url"] = new JsonObject { ["url"] = $"data:{mime};base64,{b64}" }
                        });
                    }
                }
                catch { }
            }
            else if (kind == "video" && File.Exists(path))
            {
                var sizeMb = new FileInfo(path).Length / (1024.0 * 1024.0);
                textSb.AppendLine($"\n[Attached video: {name} | path: {path} | size: {sizeMb:F2} MB]");
            }
            else if (kind == "folder" && Directory.Exists(path))
            {
                textSb.AppendLine($"\n[Attached folder: {path}]");
                try
                {
                    var entries = Directory.EnumerateFileSystemEntries(path).Take(30).Select(Path.GetFileName);
                    textSb.AppendLine("Contents: " + string.Join(", ", entries));
                }
                catch { }
            }
            else if (File.Exists(path))
            {
                try
                {
                    var fi = new FileInfo(path);
                    if (fi.Length <= 64 * 1024)
                    {
                        var content = await File.ReadAllTextAsync(path, ct);
                        textSb.AppendLine($"\n[Attached file: {name} | path: {path}]\n```\n{TruncateToolOutput(content, 12000)}\n```");
                    }
                    else
                    {
                        textSb.AppendLine($"\n[Attached file: {name} | path: {path} | size: {fi.Length} bytes]");
                    }
                }
                catch
                {
                    textSb.AppendLine($"\n[Attached file: {name} | path: {path}]");
                }
            }
        }

        summarySb.Append(string.Join(", ", names));
        summarySb.Append(']');

        if (imageParts.Count == 0)
            return (JsonValue.Create(textSb.ToString().TrimEnd())!, summarySb.ToString());

        var parts = new JsonArray
        {
            new JsonObject { ["type"] = "text", ["text"] = textSb.ToString().TrimEnd() }
        };
        foreach (var img in imageParts) parts.Add(img);
        return (parts, summarySb.ToString());
    }

    private async Task GenerateTitleAsync(string chatId, string userPrompt, Action<JsonObject> emitEvent, CancellationToken ct)
    {
        try
        {
            var titleMessages = new JsonArray
            {
                new JsonObject
                {
                    ["role"] = "system",
                    ["content"] = "Generate a concise 3 to 5 word title for this chat based on the user's message. Reply with only the title, no quotes or trailing punctuation."
                },
                new JsonObject
                {
                    ["role"] = "user",
                    ["content"] = Truncate(userPrompt, 400)
                }
            };
            var sb = new StringBuilder();
            await foreach (var ev in StreamActiveAsync(titleMessages, new JsonArray(), ct))
            {
                if (ev.Error is not null) return;
                if (ev.TextDelta is not null) sb.Append(ev.TextDelta);
            }
            var raw = sb.ToString().Trim().Trim('"', '\'', '.', '!', '?');
            var firstLine = raw.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries).FirstOrDefault()?.Trim();
            if (string.IsNullOrWhiteSpace(firstLine)) return;
            var title = Truncate(firstLine, 42);
            emitEvent(new JsonObject
            {
                ["event"] = "chat_title",
                ["chatId"] = chatId,
                ["title"] = title
            });
        }
        catch { }
    }

    public static bool IsMutatingTool(string name)
    {
        if (name is "write_markdown" or "edit_blocks" or "create_document" or "create_folder"
            or "move_item" or "rename_item" or "delete_item" or "restore_version") return true;
        if (!name.StartsWith("mcp__", StringComparison.Ordinal)) return false;

        var rest = name["mcp__".Length..];
        var sep = rest.IndexOf("__", StringComparison.Ordinal);
        var tool = (sep >= 0 ? rest[(sep + 2)..] : rest).ToLowerInvariant();
        if (tool.Length == 0) return true;

        // Default-deny for MCP tools: only treat explicitly read-only prefixes/names as non-mutating.
        string[] readOnlyPrefixes =
        [
            "read", "list", "get", "search", "find", "lookup", "view", "show",
            "describe", "check", "count", "outline", "context", "related",
            "versions", "load_skill", "query_grid", "subscribe"
        ];
        foreach (var prefix in readOnlyPrefixes)
        {
            if (tool == prefix || tool.StartsWith(prefix + "_", StringComparison.Ordinal))
                return false;
        }
        return true;
    }

    private static JsonObject TryParseJsonObject(string raw)
    {
        try { return JsonNode.Parse(raw) as JsonObject ?? new JsonObject(); }
        catch { return new JsonObject(); }
    }

    private static string Truncate(string s, int max) => s.Length <= max ? s : s[..max] + "...";

    private JsonArray BuildToolSchemas()
    {
        var arr = new JsonArray
        {
            ToolSchema("read_active_context", "Get the currently open Templnote document path, revision, and raw blocks.", new JsonObject()),
            ToolSchema("read_document", "Read a document (active or by path) as clean Markdown plus a compact block id/index list for surgical editing.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string", ["description"] = "Optional relative or absolute path (defaults to active document)." }
            }),
            ToolSchema("write_markdown", "Write full Markdown or HTML into a document (active or background path). Automatically converts HTML to Markdown.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" },
                ["markdown"] = new JsonObject { ["type"] = "string" },
                ["mode"] = new JsonObject { ["type"] = "string", ["enum"] = new JsonArray("replace", "append") }
            }, "markdown"),
            ToolSchema("edit_blocks", "Surgically edit specific blocks in a document using Markdown or HTML without rewriting the whole note.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string", ["description"] = "Optional path (defaults to active document)." },
                ["action"] = new JsonObject { ["type"] = "string", ["enum"] = new JsonArray("replace_block", "insert_after", "insert_before", "delete_block", "replace_range") },
                ["block_id"] = new JsonObject { ["type"] = "string" },
                ["end_block_id"] = new JsonObject { ["type"] = "string" },
                ["index"] = new JsonObject { ["type"] = "integer" },
                ["markdown"] = new JsonObject { ["type"] = "string" }
            }, "action"),
            ToolSchema("list_skills", "List available Templnote workflow skills.", new JsonObject()),
            ToolSchema("load_skill", "Load detailed instructions for a Templnote skill by name.", new JsonObject
            {
                ["name"] = new JsonObject { ["type"] = "string" }
            }, "name"),
            ToolSchema("create_document", "Create a new .templnote document.", new JsonObject
            {
                ["title"] = new JsonObject { ["type"] = "string" },
                ["folder"] = new JsonObject { ["type"] = "string" },
                ["open"] = new JsonObject { ["type"] = "boolean" }
            }, "title"),
            ToolSchema("create_folder", "Create a folder inside the Templnote vault.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" }
            }, "path"),
            ToolSchema("search_vault", "Search notes and folders in the Templnote vault by keyword.", new JsonObject
            {
                ["query"] = new JsonObject { ["type"] = "string" },
                ["limit"] = new JsonObject { ["type"] = "integer" }
            }, "query"),
            ToolSchema("list_items", "List files and folders inside the Templnote vault.", new JsonObject
            {
                ["folder"] = new JsonObject { ["type"] = "string" }
            }),
            ToolSchema("read_document_blocks", "Read the blocks/content of a .templnote document on disk.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" }
            }, "path"),
            ToolSchema("move_item", "Move a document or folder inside the Templnote vault.", new JsonObject
            {
                ["source"] = new JsonObject { ["type"] = "string" },
                ["destination"] = new JsonObject { ["type"] = "string" }
            }, "source", "destination"),
            ToolSchema("rename_item", "Rename a document or folder inside the Templnote vault.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" },
                ["new_name"] = new JsonObject { ["type"] = "string" }
            }, "path", "new_name"),
            ToolSchema("delete_item", "Delete a document or folder inside the Templnote vault.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" }
            }, "path"),
            ToolSchema("list_versions", "List saved snapshot versions for a document.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" }
            }),
            ToolSchema("restore_version", "Restore a document to a previous snapshot version.", new JsonObject
            {
                ["path"] = new JsonObject { ["type"] = "string" },
                ["snapshot_id"] = new JsonObject { ["type"] = "string" }
            }, "snapshot_id")
        };
        if (_mcp is not null)
        {
            foreach (var t in _mcp.Tools)
            {
                arr.Add(new JsonObject
                {
                    ["type"] = "function",
                    ["function"] = new JsonObject
                    {
                        ["name"] = t.NamespacedName,
                        ["description"] = $"[{t.ServerName}] {t.Description}",
                        ["parameters"] = t.InputSchema.DeepClone()
                    }
                });
            }
        }
        return arr;
    }

    private static JsonObject ToolSchema(string name, string desc, JsonObject props, params string[] required)
    {
        var req = new JsonArray();
        foreach (var r in required) req.Add(r);
        return new JsonObject
        {
            ["type"] = "function",
            ["function"] = new JsonObject
            {
                ["name"] = name,
                ["description"] = desc,
                ["parameters"] = new JsonObject
                {
                    ["type"] = "object",
                    ["properties"] = props,
                    ["required"] = req
                }
            }
        };
    }
}
