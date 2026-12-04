using System.Collections.Concurrent;
using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Harness;
using Templnote.Harness.Automations;
using Templnote.Harness.Mcp;
using Templnote.Harness.Providers;
using Templnote.Harness.Secrets;
using Templnote.Harness.Skills;

SkillManager.EnsureBuiltInSkillsOnDisk();
var vault = new DpapiSecretVault();
var writeGate = new object();
var runningTasks = new ConcurrentDictionary<string, (string ChatId, CancellationTokenSource Cts)>();

void Emit(JsonObject obj)
{
    lock (writeGate)
    {
        Console.Out.WriteLine(obj.ToJsonString());
        Console.Out.Flush();
    }
}

await using var mcp = new McpClientManager(vault);
var agent = new HarnessAgent(vault, ExecuteVaultToolAsync, mcp: mcp);
using var automations = new AutomationRunner(async (task, ct) =>
{
    var prompt = string.IsNullOrWhiteSpace(task.TargetPath)
        ? task.Prompt
        : $"{task.Prompt}\n\nWrite the result to background document '{task.TargetPath}' using write_markdown.";
    await agent.RunTurnAsync($"auto_{task.Id}", prompt, null, Emit, ct);
});
automations.Start();
_ = Task.Run(async () =>
{
    await mcp.ReloadAsync();
    EmitStatus();
});

void EmitStatus()
{
    var servers = new JsonArray();
    foreach (var s in mcp.ConnectedServers) servers.Add(s);
    var autoArr = new JsonArray();
    foreach (var a in automations.Tasks) autoArr.Add(a.ToJson());
    Emit(new JsonObject
    {
        ["event"] = "status",
        ["hasApiKey"] = vault.HasSecret(OpenRouterClient.ApiKeySecretName),
        ["hasOpenRouterKey"] = vault.HasSecret(OpenRouterClient.ApiKeySecretName),
        ["hasGoogleKey"] = vault.HasSecret(GeminiClient.ApiKeySecretName),
        ["mcpServers"] = servers,
        ["mcpToolCount"] = mcp.Tools.Count,
        ["automations"] = autoArr
    });
}

async Task FetchAndEmitModelsAsync(string provider)
{
    try
    {
        var (models, error) = await agent.FetchProviderModelsAsync(provider);
        var arr = new JsonArray();
        foreach (var (id, name) in models)
            arr.Add(new JsonObject { ["id"] = id, ["name"] = name });
        var ev = new JsonObject
        {
            ["event"] = "provider_models",
            ["provider"] = provider,
            ["models"] = arr
        };
        if (!string.IsNullOrWhiteSpace(error))
            ev["error"] = error;
        Emit(ev);
    }
    catch (Exception ex)
    {
        Emit(new JsonObject
        {
            ["event"] = "provider_models",
            ["provider"] = provider,
            ["models"] = new JsonArray(),
            ["error"] = ex.Message
        });
    }
}

string? line;
while ((line = await Console.In.ReadLineAsync()) is not null)
{
    if (string.IsNullOrWhiteSpace(line)) continue;
    JsonObject? req;
    try { req = JsonNode.Parse(line) as JsonObject; }
    catch { continue; }
    if (req is null) continue;

    var method = req["method"]?.GetValue<string>() ?? string.Empty;
    var p = req["params"] as JsonObject ?? new JsonObject();

    switch (method)
    {
        case "configure":
        {
            var targetProvider = p["provider"]?.GetValue<string>() ?? "openrouter";
            var secretName = string.Equals(targetProvider, "google", StringComparison.OrdinalIgnoreCase)
                ? GeminiClient.ApiKeySecretName
                : OpenRouterClient.ApiKeySecretName;
            bool keyUpdated = false;
            if (p["clearProvider"]?.GetValue<string>() is string clearProv && !string.IsNullOrWhiteSpace(clearProv))
            {
                var clearSecret = string.Equals(clearProv, "google", StringComparison.OrdinalIgnoreCase)
                    ? GeminiClient.ApiKeySecretName
                    : OpenRouterClient.ApiKeySecretName;
                vault.DeleteSecret(clearSecret);
            }
            if (p["apiKey"]?.GetValue<string>() is string key && !string.IsNullOrWhiteSpace(key))
            {
                vault.SetSecret(secretName, key.Trim());
                keyUpdated = true;
            }
            if (p["modelId"]?.GetValue<string>() is string model)
                agent.ModelId = model.Trim();
            if (p["modelProvider"]?.GetValue<string>() is string mp && !string.IsNullOrWhiteSpace(mp))
                agent.ModelProvider = mp.Trim().ToLowerInvariant();
            if (p["approvalMode"]?.GetValue<string>() is string mode)
                agent.ApprovalMode = mode == "auto" ? ApprovalMode.AutoApprove : ApprovalMode.AskBeforeEditing;
            Emit(new JsonObject
            {
                ["event"] = "configured",
                ["hasApiKey"] = vault.HasSecret(OpenRouterClient.ApiKeySecretName),
                ["hasOpenRouterKey"] = vault.HasSecret(OpenRouterClient.ApiKeySecretName),
                ["hasGoogleKey"] = vault.HasSecret(GeminiClient.ApiKeySecretName),
                ["modelId"] = agent.ModelId,
                ["modelProvider"] = agent.ModelProvider,
                ["approvalMode"] = agent.ApprovalMode == ApprovalMode.AutoApprove ? "auto" : "ask"
            });
            if (keyUpdated)
            {
                var prov = targetProvider.ToLowerInvariant();
                _ = Task.Run(async () => await FetchAndEmitModelsAsync(prov));
            }
            break;
        }

        case "fetch_models":
        {
            var prov = (p["provider"]?.GetValue<string>() ?? "openrouter").ToLowerInvariant();
            _ = Task.Run(async () => await FetchAndEmitModelsAsync(prov));
            break;
        }

        case "run_prompt":
        {
            var chatId = p["chatId"]?.GetValue<string>() ?? "default";
            var taskId = p["taskId"]?.GetValue<string>() ?? Guid.NewGuid().ToString("N")[..8];
            var prompt = p["prompt"]?.GetValue<string>() ?? string.Empty;
            var selection = p["selection"]?.GetValue<string>();
            var attachments = p["attachments"] as JsonArray;
            var cts = new CancellationTokenSource();
            runningTasks[taskId] = (chatId, cts);
            _ = Task.Run(async () =>
            {
                try { await agent.RunTurnAsync(chatId, taskId, prompt, selection, Emit, cts.Token, attachments); }
                catch (Exception ex)
                {
                    Emit(new JsonObject
                    {
                        ["event"] = "task_error",
                        ["chatId"] = chatId,
                        ["taskId"] = taskId,
                        ["error"] = ex.Message
                    });
                }
                finally
                {
                    if (runningTasks.TryRemove(taskId, out var entry))
                        entry.Cts.Dispose();
                }
            });
            break;
        }

        case "complete_text":
        {
            var requestId = p["requestId"]?.GetValue<string>() ?? Guid.NewGuid().ToString("N");
            var prompt = p["prompt"]?.GetValue<string>() ?? string.Empty;
            _ = Task.Run(async () =>
            {
                try
                {
                    var (text, error) = await agent.CompleteTextAsync(prompt);
                    Emit(new JsonObject
                    {
                        ["event"] = "text_completion",
                        ["requestId"] = requestId,
                        ["text"] = text,
                        ["error"] = error
                    });
                }
                catch (Exception ex)
                {
                    Emit(new JsonObject
                    {
                        ["event"] = "text_completion",
                        ["requestId"] = requestId,
                        ["text"] = string.Empty,
                        ["error"] = ex.Message
                    });
                }
            });
            break;
        }

        case "cancel_task":
        {
            var taskId = p["taskId"]?.GetValue<string>();
            var chatId = p["chatId"]?.GetValue<string>();
            if (!string.IsNullOrWhiteSpace(taskId) && runningTasks.TryGetValue(taskId, out var entry))
            {
                try { entry.Cts.Cancel(); } catch (ObjectDisposedException) { }
            }
            else if (!string.IsNullOrWhiteSpace(chatId))
            {
                foreach (var kv in runningTasks)
                {
                    if (kv.Value.ChatId == chatId)
                    {
                        try { kv.Value.Cts.Cancel(); } catch (ObjectDisposedException) { }
                    }
                }
            }
            break;
        }

        case "approve":
        {
            var approvalId = p["approvalId"]?.GetValue<string>() ?? string.Empty;
            var approved = p["approved"]?.GetValue<bool>() ?? false;
            agent.ResolveApproval(approvalId, approved);
            break;
        }

        case "reload_mcp":
            _ = Task.Run(async () =>
            {
                await mcp.ReloadAsync();
                EmitStatus();
            });
            break;

        case "run_automation":
        {
            var id = p["id"]?.GetValue<string>() ?? string.Empty;
            _ = Task.Run(() => automations.RunByIdAsync(id));
            break;
        }

        case "new_chat":
        {
            var chatId = p["chatId"]?.GetValue<string>();
            agent.ResetChat(chatId);
            Emit(new JsonObject { ["event"] = "chat_reset", ["chatId"] = chatId ?? "default" });
            break;
        }

        case "delete_chat":
        {
            var chatId = p["chatId"]?.GetValue<string>();
            if (!string.IsNullOrWhiteSpace(chatId))
                agent.DeleteChat(chatId);
            break;
        }

        case "restore_chats":
        {
            if (p["chats"] is JsonArray chats)
            {
                foreach (var c in chats)
                {
                    if (c is not JsonObject obj) continue;
                    var cid = obj["chatId"]?.GetValue<string>();
                    if (!string.IsNullOrWhiteSpace(cid) && obj["history"] is JsonArray hist)
                        agent.RestoreChat(cid, hist);
                }
            }
            break;
        }

        case "list_status":
            automations.Reload();
            EmitStatus();
            break;
    }
}

static string? ResolveVaultPath(string? rel) => AppPaths.ResolveVaultPath(rel);

static async Task<JsonObject> ExecuteVaultToolAsync(string toolName, JsonObject args, CancellationToken ct)
{
    switch (toolName)
    {
        case "create_folder":
        {
            var target = ResolveVaultPath(args["path"]?.GetValue<string>());
            if (target is null) return new JsonObject { ["error"] = "Invalid or escaping path" };
            Directory.CreateDirectory(target);
            return new JsonObject { ["created"] = true, ["path"] = target };
        }
        case "move_item":
        {
            var src = ResolveVaultPath(args["source"]?.GetValue<string>());
            var dst = ResolveVaultPath(args["destination"]?.GetValue<string>());
            var root = Path.GetFullPath(AppPaths.DocumentsDirectory()).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            if (src is null || dst is null || string.Equals(src, root, StringComparison.OrdinalIgnoreCase))
                return new JsonObject { ["error"] = "Invalid or escaping path" };
            if (!File.Exists(src) && !Directory.Exists(src)) return new JsonObject { ["error"] = "Source does not exist" };
            if (Path.GetDirectoryName(dst) is string parent) Directory.CreateDirectory(parent);
            if (Directory.Exists(src)) Directory.Move(src, dst);
            else File.Move(src, dst, overwrite: false);
            return new JsonObject { ["moved"] = true, ["source"] = src, ["destination"] = dst };
        }
        case "rename_item":
        {
            var src = ResolveVaultPath(args["path"]?.GetValue<string>());
            var root = Path.GetFullPath(AppPaths.DocumentsDirectory()).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            var newName = (args["new_name"]?.GetValue<string>() ?? string.Empty).Trim();
            if (src is null || string.Equals(src, root, StringComparison.OrdinalIgnoreCase)
                || string.IsNullOrWhiteSpace(newName) || newName is "." or ".."
                || newName.Contains('/') || newName.Contains('\\') || newName.Contains(':'))
                return new JsonObject { ["error"] = "Invalid path or new_name" };
            var parent = Path.GetDirectoryName(src);
            var dst = parent is null ? null : ResolveVaultPath(Path.Combine(parent, newName));
            if (dst is null) return new JsonObject { ["error"] = "Invalid destination" };
            if (Directory.Exists(src)) Directory.Move(src, dst);
            else if (File.Exists(src)) File.Move(src, dst, overwrite: false);
            else return new JsonObject { ["error"] = "Path does not exist" };
            return new JsonObject { ["renamed"] = true, ["new_path"] = dst };
        }
        case "delete_item":
        {
            var target = ResolveVaultPath(args["path"]?.GetValue<string>());
            var root = Path.GetFullPath(AppPaths.DocumentsDirectory()).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            if (target is null || string.Equals(target, root, StringComparison.OrdinalIgnoreCase))
                return new JsonObject { ["error"] = "Invalid path or cannot delete vault root" };
            if (Directory.Exists(target)) Directory.Delete(target, recursive: true);
            else if (File.Exists(target)) File.Delete(target);
            else return new JsonObject { ["error"] = "Path does not exist" };
            return new JsonObject { ["deleted"] = true, ["path"] = target };
        }
        case "list_items":
        {
            var folder = args["folder"]?.GetValue<string>();
            var dir = string.IsNullOrWhiteSpace(folder) ? AppPaths.DocumentsDirectory() : ResolveVaultPath(folder);
            if (dir is null || !Directory.Exists(dir)) return new JsonObject { ["error"] = "Folder not found" };
            var items = new JsonArray();
            foreach (var d in Directory.GetDirectories(dir))
                items.Add(new JsonObject { ["kind"] = "folder", ["name"] = Path.GetFileName(d), ["path"] = d });
            foreach (var f in Directory.GetFiles(dir, "*.templnote"))
                items.Add(new JsonObject { ["kind"] = "note", ["name"] = Path.GetFileName(f), ["path"] = f });
            return new JsonObject { ["items"] = items };
        }
        case "search_vault":
        {
            var query = args["query"]?.GetValue<string>() ?? string.Empty;
            var limit = Math.Clamp(args["limit"]?.GetValue<int>() ?? 20, 1, 50);
            var root = AppPaths.DocumentsDirectory();
            var hits = new JsonArray();
            if (Directory.Exists(root))
            {
                foreach (var file in Directory.EnumerateFiles(root, "*.templnote", SearchOption.AllDirectories))
                {
                    if (hits.Count >= limit) break;
                    if (Path.GetFileName(file).Contains(query, StringComparison.OrdinalIgnoreCase))
                    {
                        hits.Add(new JsonObject { ["path"] = file, ["name"] = Path.GetFileNameWithoutExtension(file) });
                        continue;
                    }
                    var fi = new FileInfo(file);
                    if (fi.Length > 4 * 1024 * 1024) continue;
                    var text = await File.ReadAllTextAsync(file, ct);
                    if (text.Contains(query, StringComparison.OrdinalIgnoreCase))
                    {
                        hits.Add(new JsonObject { ["path"] = file, ["name"] = Path.GetFileNameWithoutExtension(file) });
                    }
                }
            }
            return new JsonObject { ["results"] = hits };
        }
        case "read_document_blocks":
        {
            var target = ResolveVaultPath(args["path"]?.GetValue<string>());
            if (target is null || !File.Exists(target)) return new JsonObject { ["error"] = "Document not found" };
            var raw = await File.ReadAllTextAsync(target, ct);
            return JsonNode.Parse(raw) as JsonObject ?? new JsonObject { ["raw"] = raw };
        }
        case "list_skills":
            return SkillManager.ListSkillsJson();
        case "load_skill":
        {
            var name = args["name"]?.GetValue<string>() ?? string.Empty;
            var skill = SkillManager.LoadSkill(name);
            if (skill is null) return new JsonObject { ["error"] = $"Skill '{name}' not found" };
            return new JsonObject
            {
                ["name"] = skill.Name,
                ["description"] = skill.Description,
                ["instructions"] = skill.Instructions
            };
        }
    }

    var controlMethod = toolName switch
    {
        "read_active_context" => "context",
        "read_document" => "read_markdown",
        "write_markdown" => "import_markdown",
        "edit_blocks" => "patch_markdown",
        "create_document" => "create",
        "list_versions" => "versions",
        "restore_version" => "restore_version",
        _ => string.Empty
    };
    if (controlMethod.Length == 0)
        return new JsonObject { ["error"] = $"Unknown tool: {toolName}" };

    return await CallControlAsync(controlMethod, args, ct);
}

static async Task<JsonObject> CallControlAsync(string method, JsonObject parameters, CancellationToken ct)
{
    var controlPath = Path.Combine(AppPaths.ConfigDirectory(), "ai-control.json");
    if (!File.Exists(controlPath))
        return new JsonObject { ["error"] = "Templnote desktop control endpoint not found." };

    var desc = JsonNode.Parse(await File.ReadAllTextAsync(controlPath, ct)) as JsonObject;
    var host = desc?["host"]?.GetValue<string>() ?? "127.0.0.1";
    var port = desc?["port"]?.GetValue<int>() ?? 0;
    var token = desc?["token"]?.GetValue<string>() ?? string.Empty;
    if (port <= 0 || token.Length == 0)
        return new JsonObject { ["error"] = "Invalid ai-control.json" };
    if (!string.Equals(host, "localhost", StringComparison.OrdinalIgnoreCase) &&
        !(System.Net.IPAddress.TryParse(host, out var controlIp) && System.Net.IPAddress.IsLoopback(controlIp)))
        return new JsonObject { ["error"] = "Refusing non-loopback control endpoint" };

    using var tcp = new TcpClient();
    await tcp.ConnectAsync(host, port, ct);
    await using var stream = tcp.GetStream();
    using var reader = new StreamReader(stream, Encoding.UTF8);
    var req = new JsonObject
    {
        ["id"] = 1,
        ["token"] = token,
        ["method"] = method,
        ["params"] = parameters.DeepClone()
    };
    var bytes = Encoding.UTF8.GetBytes(req.ToJsonString() + "\n");
    await stream.WriteAsync(bytes, ct);
    await stream.FlushAsync(ct);

    var replyLine = await reader.ReadLineAsync(ct);
    if (replyLine is null) return new JsonObject { ["error"] = "No reply from Templnote" };
    return JsonNode.Parse(replyLine) as JsonObject ?? new JsonObject { ["raw"] = replyLine };
}
