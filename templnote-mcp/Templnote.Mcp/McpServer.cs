using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Mcp;

public sealed class McpServer : IDisposable
{
    private sealed record Tool(string Name, string Description, JsonObject Schema, string Method, bool WaitForEvent);

    private static JsonObject EmptySchema() => new()
    {
        ["$schema"] = "http://json-schema.org/draft-07/schema#",
        ["type"] = "object",
        ["properties"] = new JsonObject()
    };

    private static readonly Tool[] Tools =
    {
        new("templnote_context", "Get the open Templnote document path, revision and blocks.",
            EmptySchema(), "context", false),
        new("templnote_create_document", "Create a new .templnote document in Templnote's documents folder and open it.",
            new JsonObject
            {
                ["type"] = "object",
                ["properties"] = new JsonObject { ["title"] = new JsonObject { ["type"] = "string" } },
                ["additionalProperties"] = false,
                ["$schema"] = "http://json-schema.org/draft-07/schema#"
            }, "create", false),
        new("templnote_apply", "Apply a batch of Templnote Command JSON objects in one transaction.",
            new JsonObject
            {
                ["type"] = "object",
                ["properties"] = new JsonObject
                {
                    ["commands"] = new JsonObject
                    {
                        ["type"] = "array",
                        ["items"] = new JsonObject { ["type"] = "object", ["additionalProperties"] = true }
                    }
                },
                ["required"] = new JsonArray("commands"),
                ["additionalProperties"] = false,
                ["$schema"] = "http://json-schema.org/draft-07/schema#"
            }, "apply", false),
        new("templnote_stream_start", "Start a live writing stream into the open document.",
            EmptySchema(), "stream_start", false),
        new("templnote_stream_delta", "Append one text chunk to the active stream.",
            new JsonObject
            {
                ["type"] = "object",
                ["properties"] = new JsonObject { ["text"] = new JsonObject { ["type"] = "string" } },
                ["required"] = new JsonArray("text"),
                ["additionalProperties"] = false,
                ["$schema"] = "http://json-schema.org/draft-07/schema#"
            }, "stream_delta", false),
        new("templnote_stream_end", "Finish the stream and commit it as one revision.",
            EmptySchema(), "stream_end", false),
        new("templnote_cancel", "Cancel the active stream and revert to the last committed state.",
            EmptySchema(), "cancel", false),
        new("templnote_write_markdown", "Write Markdown into Templnote. Templnote parses it into typed blocks (headings, quotes, lists, tables, code, dividers). Use mode=replace for rewrite/refactor, mode=append for new content.",
            new JsonObject
            {
                ["type"] = "object",
                ["properties"] = new JsonObject
                {
                    ["markdown"] = new JsonObject { ["type"] = "string" },
                    ["mode"] = new JsonObject { ["type"] = "string", ["enum"] = new JsonArray("replace", "append") }
                },
                ["required"] = new JsonArray("markdown"),
                ["additionalProperties"] = false,
                ["$schema"] = "http://json-schema.org/draft-07/schema#"
            }, "import_markdown", false),
        new("templnote_subscribe", "Wait for the next patch event from Templnote (useful for verification).",
            EmptySchema(), "subscribe", true)
    };

    private const int MaxLineChars = 4 * 1024 * 1024;
    private TextWriter? _output;
    private readonly SemaphoreSlim _outputLock = new(1, 1);
    private Task _dispatchTail = Task.CompletedTask;

    public void Dispose()
    {
        try { _dispatchTail.GetAwaiter().GetResult(); } catch { }
        _outputLock.Dispose();
    }

    private async Task WriteResponse(JsonObject response)
    {
        if (_output is null) return;
        await _outputLock.WaitAsync();
        try
        {
            await _output.WriteLineAsync(Json.Serialize(response));
            await _output.FlushAsync();
        }
        finally { _outputLock.Release(); }
    }

    public async Task RunAsync(TextReader input, TextWriter output)
    {
        _output = output;
        string? line;
        while ((line = await input.ReadLineAsync()) is not null)
        {
            if (line.Length == 0) continue;
            if (line.Length > MaxLineChars)
            {
                await WriteResponse(Error(null, -32600, "Request exceeds maximum size."));
                continue;
            }
            var parsed = Json.Parse(line);
            if (parsed is not JsonObject request)
            {
                await WriteResponse(Error(null, -32700, "Invalid JSON-RPC request."));
                continue;
            }
            var jsonrpc = Json.Str(Json.Get(request, "jsonrpc"));
            var id = Json.Get(request, "id")?.DeepClone();
            if (jsonrpc.Length > 0 && jsonrpc != "2.0")
            {
                await WriteResponse(Error(id, -32600, "Unsupported jsonrpc version."));
                continue;
            }
            var method = Json.Str(Json.Get(request, "method"));
            if (method.StartsWith("notifications/", StringComparison.Ordinal)) continue;

            id ??= JsonValue.Create((string?)null);
            if (method == "tools/call")
            {
                var rawParams = Json.Get(request, "params");
                if (rawParams is not null && rawParams is not JsonObject)
                {
                    await WriteResponse(Error(id, -32602, "Invalid params: expected JSON object."));
                    continue;
                }
                // Keep tool responses in request order (stream_* is stateful)
                // without blocking the stdio reader on a subscribe wait.
                var parameters = rawParams as JsonObject ?? new JsonObject();
                var previous = _dispatchTail;
                _dispatchTail = Task.Run(async () =>
                {
                    try { await previous; } catch { /* previous dispatch failure does not poison subsequent calls */ }
                    try { await WriteResponse(await CallTool(id, parameters)); } catch { /* ignore broken pipe */ }
                });
                continue;
            }
            var response = method switch
            {
                "initialize" => Initialize(id),
                "tools/list" => ListTools(id),
                _ => Error(id, -32601, "Method not found: " + method)
            };
            await WriteResponse(response);
        }
        try { await _dispatchTail; } catch { }
        _output = null;
    }

    private static JsonObject Initialize(JsonNode? id) => new()
    {
        ["jsonrpc"] = "2.0",
        ["id"] = id?.DeepClone(),
        ["result"] = new JsonObject
        {
            ["protocolVersion"] = "2024-11-05",
            ["capabilities"] = new JsonObject { ["tools"] = new JsonObject { ["listChanged"] = true } },
            ["serverInfo"] = new JsonObject { ["name"] = "templnote-mcp", ["version"] = "0.1.0" }
        }
    };

    private static JsonObject ListTools(JsonNode? id)
    {
        var tools = new JsonArray();
        foreach (var tool in Tools)
            tools.Add(new JsonObject
            {
                ["name"] = tool.Name,
                ["description"] = tool.Description,
                ["inputSchema"] = tool.Schema.DeepClone()
            });
        return new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = id?.DeepClone(),
            ["result"] = new JsonObject { ["tools"] = tools }
        };
    }

    private static JsonObject Error(JsonNode? id, int code, string message) => new()
    {
        ["jsonrpc"] = "2.0",
        ["id"] = id?.DeepClone(),
        ["error"] = new JsonObject { ["code"] = code, ["message"] = message }
    };

    private static async Task<JsonObject> CallTool(JsonNode? id, JsonObject arguments)
    {
        var name = Json.Str(Json.Get(arguments, "name"));
        var parameters = Json.Get(arguments, "arguments") as JsonObject ?? new JsonObject();
        var tool = Tools.FirstOrDefault(t => t.Name == name);
        JsonNode? result;
        try
        {
            if (tool is null) throw new InvalidOperationException("Unknown tool: " + name);
            var payload = BuildParameters(tool, parameters);
            result = await ControlClient.RequestAsync(tool.Method, payload, tool.WaitForEvent);
            var text = result is null ? "null" : Json.Serialize(result);
            return new JsonObject
            {
                ["jsonrpc"] = "2.0",
                ["id"] = id?.DeepClone(),
                ["result"] = new JsonObject
                {
                    ["content"] = new JsonArray(new JsonObject { ["type"] = "text", ["text"] = text })
                }
            };
        }
        catch (ArgumentException ex)
        {
            return ToolError(id, ex.Message);
        }
        catch (InvalidOperationException ex)
        {
            return ToolError(id, ex.Message);
        }
        catch (Exception)
        {
            return ToolError(id, "Internal error executing tool.");
        }
    }

    private static JsonObject ToolError(JsonNode? id, string message) => new()
    {
        ["jsonrpc"] = "2.0",
        ["id"] = id?.DeepClone(),
        ["result"] = new JsonObject
        {
            ["content"] = new JsonArray(new JsonObject { ["type"] = "text", ["text"] = message }),
            ["isError"] = true
        }
    };

    private static JsonObject BuildParameters(Tool tool, JsonObject arguments)
    {
        switch (tool.Name)
        {
            case "templnote_create_document":
            {
                var title = OptionalString(arguments, "title", "Untitled");
                if (title.Contains('/') || title.Contains('\\') || title.Contains("..", StringComparison.Ordinal) || title.Length > 200)
                    throw new ArgumentException("Invalid document title.");
                return new JsonObject { ["title"] = title };
            }
            case "templnote_apply":
            {
                if (Json.Get(arguments, "commands") is not JsonArray arr || arr.Any(item => item is not JsonObject))
                    throw new ArgumentException("'commands' must be an array of command objects.");
                return new JsonObject { ["commands"] = arr.DeepClone() };
            }
            case "templnote_stream_delta":
            {
                if (Json.Get(arguments, "text") is not JsonValue v || !v.TryGetValue<string>(out var text))
                    throw new ArgumentException("'text' must be a string.");
                return new JsonObject { ["text"] = text };
            }
            case "templnote_write_markdown":
            {
                if (Json.Get(arguments, "markdown") is not JsonValue mv || !mv.TryGetValue<string>(out var markdown))
                    throw new ArgumentException("'markdown' must be a string.");
                var mode = OptionalString(arguments, "mode", "replace");
                if (mode is not ("replace" or "append"))
                    throw new ArgumentException("'mode' must be 'replace' or 'append'.");
                return new JsonObject
                {
                    ["markdown"] = markdown,
                    ["mode"] = mode
                };
            }
            default:
                return new JsonObject();
        }
    }

    private static string OptionalString(JsonObject obj, string key, string fallback)
    {
        var value = Json.Str(Json.Get(obj, key));
        return value.Length == 0 ? fallback : value;
    }
}
