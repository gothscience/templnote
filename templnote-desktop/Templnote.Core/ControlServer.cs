using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Threading.Channels;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Core;

public sealed class ControlServer : IDisposable
{
    private const int MaxLineBytes = 1024 * 1024;
    private const int FlushIntervalMs = 60;
    private const int ImmediateFlushBytes = 4096;
    private const int MaxClients = 32;
    private const int MaxQueuedMessages = 256;

    private sealed class Client
    {
        public required TcpClient Tcp { get; init; }
        public bool Subscribed { get; set; }
        public bool SubscribeAfterReply { get; set; }
        public Channel<JsonObject> Outbound { get; } = Channel.CreateBounded<JsonObject>(
            new BoundedChannelOptions(MaxQueuedMessages)
            {
                SingleReader = true,
                SingleWriter = false,
                FullMode = BoundedChannelFullMode.Wait
            });
        public CancellationTokenSource Cancellation { get; } = new();
        public byte[] ReadBuffer { get; } = new byte[4096];
        public int ReadOffset { get; set; }
        public int ReadCount { get; set; }
    }

    private readonly EditorHost _host;
    private readonly string _configDir;
    private readonly GridService? _grids;
    private TcpListener? _listener;
    private CancellationTokenSource? _cancellation;
    private readonly List<Client> _clients = new();
    private readonly object _gate = new();
    private string _token = string.Empty;
    private Timer? _flushTimer;
    private readonly object _streamGate = new();
    private bool _streaming;
    private bool _autoCommitBeforeStream = true;
    private string _streamBlockId = string.Empty;
    private int _streamPosition;
    private readonly StringBuilder _streamBuffer = new();

    public bool IsRunning => _listener is not null;
    public int Port { get; private set; }
    public string Token => _token;
    public string EndpointPath => Path.Combine(_configDir, "ai-control.json");

    public event Action<string>? ErrorOccurred;
    public event Action<string, string>? BackgroundDocumentChanged;

    private readonly Action<Templnote.Engine.Patch> _onPatchApplied;

    public ControlServer(EditorHost host, string configDir, GridService? grids = null)
    {
        _host = host;
        _configDir = configDir;
        _grids = grids;
        _onPatchApplied = patch => PublishPatch(patch.ToJson());
        _host.PatchApplied += _onPatchApplied;
    }

    public bool Start(ushort requestedPort, out string error)
    {
        error = string.Empty;
        lock (_gate)
        {
            if (_listener is not null) return true;
        }
        Directory.CreateDirectory(_configDir);
        var requested = requestedPort == 0 ? 47519 : (int)requestedPort;
        if (File.Exists(EndpointPath))
        {
            try
            {
                var saved = Json.Parse(File.ReadAllText(EndpointPath)) as JsonObject;
                var token = Json.Str(Json.Get(saved, "token"));
                var port = Json.Int(Json.Get(saved, "port"));
                if (token.Length > 0) _token = token;
                if (requestedPort == 0 && port > 0) requested = port;
            }
            catch { /* corrupt descriptor is ignored */ }
        }
        if (_token.Length == 0) _token = Convert.ToHexString(RandomNumberGenerator.GetBytes(32)).ToLowerInvariant();

        TcpListener listener;
        try
        {
            listener = new TcpListener(IPAddress.Loopback, requested);
            listener.Start();
        }
        catch (SocketException) when (requestedPort == 0)
        {
            try { listener = new TcpListener(IPAddress.Loopback, 0); listener.Start(); }
            catch (Exception ex) { error = ex.Message; return false; }
        }
        catch (Exception ex) { error = ex.Message; return false; }

        Port = ((IPEndPoint)listener.LocalEndpoint).Port;
        var descriptor = new JsonObject
        {
            ["port"] = Port,
            ["token"] = _token,
            ["host"] = "127.0.0.1"
        };
        var endpointJson = descriptor.ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true });
        var endpointTmp = EndpointPath + ".tmp";
        File.WriteAllText(endpointTmp, endpointJson);
        File.Move(endpointTmp, EndpointPath, overwrite: true);
        RestrictFileToCurrentUser(EndpointPath);
        var cts = new CancellationTokenSource();
        lock (_gate)
        {
            _listener = listener;
            _cancellation = cts;
        }
        _ = Task.Run(() => AcceptLoop(listener, cts.Token));
        return true;
    }

    private static void RestrictFileToCurrentUser(string path)
    {
        if (!OperatingSystem.IsWindows()) return;
        try
        {
            var identity = System.Security.Principal.WindowsIdentity.GetCurrent().User;
            if (identity is null) return;
            var fi = new FileInfo(path);
            var sec = new System.Security.AccessControl.FileSecurity();
            sec.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
            sec.AddAccessRule(new System.Security.AccessControl.FileSystemAccessRule(
                identity,
                System.Security.AccessControl.FileSystemRights.FullControl,
                System.Security.AccessControl.AccessControlType.Allow));
            fi.SetAccessControl(sec);
        }
        catch { }
    }

    private async Task AcceptLoop(TcpListener listener, CancellationToken token)
    {
        try
        {
            while (!token.IsCancellationRequested)
            {
                var client = await listener.AcceptTcpClientAsync(token);
                var entry = new Client { Tcp = client };
                lock (_gate)
                {
                    if (_clients.Count >= MaxClients)
                    {
                        client.Close();
                        continue;
                    }
                    _clients.Add(entry);
                }
                _ = Task.Run(() => ReceiveLoop(entry));
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) { ErrorOccurred?.Invoke(ex.Message); }
    }

    private async Task ReceiveLoop(Client client)
    {
        Task? writerTask = null;
        try
        {
            // Single writer per client keeps replies and patch events ordered.
            writerTask = Task.Run(async () =>
            {
                try
                {
                    await foreach (var message in client.Outbound.Reader.ReadAllAsync(client.Cancellation.Token))
                        WriteSocket(client, message);
                }
                catch (OperationCanceledException) { }
            });
            var stream = client.Tcp.GetStream();
            while (!client.Cancellation.IsCancellationRequested)
            {
                var (line, tooLarge) = await ReadLineLimitedAsync(client, stream, MaxLineBytes, client.Cancellation.Token);
                if (tooLarge)
                {
                    Send(client, new JsonObject { ["ok"] = false, ["error"] = "request too large" });
                    break;
                }
                if (line is null) break;
                var request = Json.Parse(line) as JsonObject;
                if (request is null)
                {
                    Send(client, new JsonObject { ["ok"] = false, ["error"] = "invalid JSON" });
                    continue;
                }
                JsonObject reply;
                try
                {
                    reply = Handle(client, request);
                }
                catch (Exception ex)
                {
                    reply = new JsonObject { ["id"] = request["id"]?.DeepClone(), ["ok"] = false, ["error"] = ex.Message };
                }
                Send(client, reply);
                if (client.SubscribeAfterReply)
                {
                    lock (_gate) client.Subscribed = Json.Bool(Json.Get(reply, "ok"));
                    client.SubscribeAfterReply = false;
                }
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) { ErrorOccurred?.Invoke(ex.Message); }
        finally
        {
            client.Outbound.Writer.TryComplete();
            if (writerTask is not null)
            {
                try { await writerTask; } catch { }
            }
            lock (_gate) _clients.Remove(client);
            lock (_streamGate)
            {
                if (_streaming && _clients.Count == 0)
                {
                    _flushTimer?.Dispose();
                    _flushTimer = null;
                    _streamBuffer.Clear();
                    _streaming = false;
                    _host.IsStreaming = false;
                    _host.AutoCommit = _autoCommitBeforeStream;
                }
            }
            client.Cancellation.Cancel();
            client.Cancellation.Dispose();
            client.Tcp.Close();
        }
    }

    private static string DecodeLine(MemoryStream ms)
    {
        var len = (int)ms.Length;
        var data = ms.GetBuffer();
        if (len > 0 && data[len - 1] == (byte)'\r') len--;
        var text = Encoding.UTF8.GetString(data, 0, len);
        return text.Length > 0 && text[0] == '\uFEFF' ? text[1..] : text;
    }

    private static async Task<(string? Line, bool TooLarge)> ReadLineLimitedAsync(Client client, Stream stream, int maxBytes, CancellationToken ct)
    {
        using var ms = new MemoryStream();
        var buf = client.ReadBuffer;
        while (true)
        {
            if (client.ReadOffset >= client.ReadCount)
            {
                client.ReadOffset = 0;
                client.ReadCount = await stream.ReadAsync(buf.AsMemory(0, buf.Length), ct);
                if (client.ReadCount == 0)
                    return ms.Length == 0 ? (null, false) : (DecodeLine(ms), false);
            }

            var available = client.ReadCount - client.ReadOffset;
            var nl = Array.IndexOf(buf, (byte)'\n', client.ReadOffset, available);
            if (nl >= 0)
            {
                var chunk = nl - client.ReadOffset;
                if (ms.Length + chunk > maxBytes) return (null, true);
                ms.Write(buf, client.ReadOffset, chunk);
                client.ReadOffset = nl + 1;
                return (DecodeLine(ms), false);
            }

            if (ms.Length + available > maxBytes) return (null, true);
            ms.Write(buf, client.ReadOffset, available);
            client.ReadOffset = client.ReadCount;
        }
    }

    private static void Send(Client client, JsonObject message)
    {
        if (!client.Outbound.Writer.TryWrite(message))
            client.Cancellation.Cancel();
    }

    private static void WriteSocket(Client client, JsonObject message)
    {
        try
        {
            if (!client.Tcp.Connected) return;
            var bytes = Encoding.UTF8.GetBytes(Json.Serialize(message) + "\n");
            var stream = client.Tcp.GetStream();
            stream.Write(bytes, 0, bytes.Length);
            stream.Flush();
        }
        catch { /* disconnected clients are ignored */ }
    }

    private void PublishPatch(JsonObject patch)
    {
        Client[] subscribers;
        lock (_gate) subscribers = _clients.Where(c => c.Subscribed).ToArray();
        if (subscribers.Length == 0) return;
        // Enqueue to each client's ordered outbound channel; socket writes
        // happen on that client's writer task, never on the UI thread.
        for (var i = 0; i < subscribers.Length; ++i)
        {
            var node = i == 0 ? patch : patch.DeepClone();
            var payload = new JsonObject { ["event"] = "patch", ["patch"] = node };
            Send(subscribers[i], payload);
        }
    }

    private static readonly Actor AgentActor = new()
    {
        Id = "mini-harness",
        Kind = Actor.ActorKind.Agent,
        DisplayName = "Harness Agent"
    };

    private JsonObject Handle(Client client, JsonObject request)
    {
        var id = Json.Get(request, "id")?.DeepClone() ?? JsonValue.Create((string?)null);
        JsonObject Reply(bool ok, JsonObject result, string error)
        {
            var reply = new JsonObject { ["id"] = id?.DeepClone(), ["ok"] = ok };
            if (ok) reply["result"] = result;
            else reply["error"] = error;
            return reply;
        }

        var providedToken = Json.Str(Json.Get(request, "token"));
        if (_token.Length == 0 || !CryptographicOperations.FixedTimeEquals(
                Encoding.UTF8.GetBytes(providedToken),
                Encoding.UTF8.GetBytes(_token)))
            return Reply(false, new JsonObject(), "unauthorized");
        var method = Json.Str(Json.Get(request, "method"));
        var parameters = Json.Get(request, "params") as JsonObject ?? new JsonObject();
        var targetPath = Json.Str(Json.Get(parameters, "path"));
        var mutating = method is "apply" or "cancel" or "import_markdown" or "patch_markdown" || method.StartsWith("stream_", StringComparison.Ordinal);
        bool hasDoc;
        lock (_host.SyncRoot) hasDoc = _host.DocumentPath is not null;
        if (mutating && targetPath.Length == 0 && !hasDoc) return Reply(false, new JsonObject(), "no document is open");

        switch (method)
        {
            case "ping": return Reply(true, new JsonObject { ["pong"] = true }, string.Empty);
            case "context": return Reply(true, _host.Context(), string.Empty);
            case "create":
            {
                var title = Json.Str(Json.Get(parameters, "title"));
                var folder = Json.Str(Json.Get(parameters, "folder"));
                var openNode = Json.Get(parameters, "open");
                var openInUi = openNode is null || openNode.GetValue<bool>();
                var dir = folder.Length > 0 ? ResolveVaultPath(folder) : null;
                if (folder.Length > 0 && dir is null)
                    return Reply(false, new JsonObject(), "folder escapes vault root");
                if (dir is not null) Directory.CreateDirectory(dir);
                if (openInUi)
                {
                    var path = _host.CreateDocument(title, dir);
                    if (path is null)
                        return Reply(false, new JsonObject(), "could not create document");
                    BackgroundDocumentChanged?.Invoke(path, "create_open");
                    return Reply(true, new JsonObject
                    {
                        ["path"] = path, ["revision"] = _host.LoadedRevision, ["open"] = true
                    }, string.Empty);
                }
                using var bgHost = new EditorHost();
                var bgPath = bgHost.CreateDocument(title, dir);
                if (bgPath is null) return Reply(false, new JsonObject(), "could not create document");
                BackgroundDocumentChanged?.Invoke(bgPath, "create");
                return Reply(true, new JsonObject
                {
                    ["path"] = bgPath, ["revision"] = bgHost.LoadedRevision, ["open"] = false
                }, string.Empty);
            }
            case "subscribe":
                // Enable broadcasts only after the acknowledgement is queued so
                // a waiting subscriber cannot mistake a patch event for the ack.
                client.SubscribeAfterReply = true;
                return Reply(true, new JsonObject { ["subscribed"] = true }, string.Empty);
            case "apply":
            {
                if (IsBackgroundTarget(targetPath, out var resolvedApplyPath))
                {
                    using var bgHost = new EditorHost();
                    if (!bgHost.LoadFromDisk(resolvedApplyPath))
                        return Reply(false, new JsonObject(), "could not load background document");
                    if (!bgHost.ApplyCommands(Commands(parameters), "harness-apply", AgentActor, out var bgApplyError))
                        return Reply(false, new JsonObject(), bgApplyError);
                    BackgroundDocumentChanged?.Invoke(resolvedApplyPath, "apply");
                    return Reply(true, new JsonObject { ["revision"] = bgHost.LoadedRevision, ["path"] = resolvedApplyPath, ["background"] = true }, string.Empty);
                }
                lock (_streamGate)
                {
                    if (_streaming) return Reply(false, new JsonObject(), "a stream is in progress");
                }
                if (!_host.ApplyCommands(Commands(parameters), "harness-apply", AgentActor, out var applyError))
                    return Reply(false, new JsonObject(), applyError);
                if (_host.DocumentPath is string appliedPath)
                    BackgroundDocumentChanged?.Invoke(appliedPath, "apply");
                return Reply(true, new JsonObject { ["revision"] = _host.LoadedRevision }, string.Empty);
            }
            case "import_markdown":
            {
                var rawInput = Json.Str(Json.Get(parameters, "markdown"));
                if (rawInput.Length == 0) rawInput = Json.Str(Json.Get(parameters, "html"));
                var markdown = NormalizeToMarkdown(rawInput);
                var mode = Json.Str(Json.Get(parameters, "mode"));
                if (mode.Length == 0) mode = "replace";
                var parsed = MarkdownParser.Parse(markdown);
                var blocks = parsed["blocks"] as JsonArray ?? new JsonArray();
                if (IsBackgroundTarget(targetPath, out var resolvedImportPath))
                {
                    using var bgHost = new EditorHost();
                    if (!bgHost.LoadFromDisk(resolvedImportPath))
                        return Reply(false, new JsonObject(), "could not load background document");
                    if (!ImportMarkdownIntoHost(bgHost, parsed, blocks, mode, out var bgImportError, out var bgCount))
                        return Reply(false, new JsonObject(), bgImportError);
                    BackgroundDocumentChanged?.Invoke(resolvedImportPath, "import_markdown");
                    return Reply(true, new JsonObject
                    {
                        ["revision"] = bgHost.LoadedRevision,
                        ["blocks"] = bgCount,
                        ["path"] = resolvedImportPath,
                        ["background"] = true
                    }, string.Empty);
                }
                lock (_streamGate)
                {
                    if (_streaming) return Reply(false, new JsonObject(), "a stream is in progress");
                }
                string importError;
                int importedCount;
                lock (_host.SyncRoot)
                {
                    if (!ImportMarkdownIntoHost(_host, parsed, blocks, mode, out importError, out importedCount))
                        return Reply(false, new JsonObject(), importError);
                }
                if (_host.DocumentPath is string importedPath)
                    BackgroundDocumentChanged?.Invoke(importedPath, "import_markdown");
                return Reply(true, new JsonObject
                {
                    ["revision"] = _host.LoadedRevision,
                    ["blocks"] = importedCount
                }, string.Empty);
            }
            case "patch_markdown":
            {
                if (IsBackgroundTarget(targetPath, out var resolvedPatchPath))
                {
                    using var bgHost = new EditorHost();
                    if (!bgHost.LoadFromDisk(resolvedPatchPath))
                        return Reply(false, new JsonObject(), "could not load background document");
                    if (!PatchMarkdownIntoHost(bgHost, parameters, out var bgPatchError, out var bgCount))
                        return Reply(false, new JsonObject(), bgPatchError);
                    BackgroundDocumentChanged?.Invoke(resolvedPatchPath, "patch_markdown");
                    return Reply(true, new JsonObject
                    {
                        ["revision"] = bgHost.LoadedRevision,
                        ["blocks"] = bgCount,
                        ["path"] = resolvedPatchPath,
                        ["background"] = true
                    }, string.Empty);
                }
                lock (_streamGate)
                {
                    if (_streaming) return Reply(false, new JsonObject(), "a stream is in progress");
                }
                string patchError;
                int patchedCount;
                lock (_host.SyncRoot)
                {
                    if (!PatchMarkdownIntoHost(_host, parameters, out patchError, out patchedCount))
                        return Reply(false, new JsonObject(), patchError);
                }
                if (_host.DocumentPath is string patchedPath)
                    BackgroundDocumentChanged?.Invoke(patchedPath, "patch_markdown");
                return Reply(true, new JsonObject
                {
                    ["revision"] = _host.LoadedRevision,
                    ["blocks"] = patchedCount
                }, string.Empty);
            }
            case "read_markdown":
            {
                if (IsBackgroundTarget(targetPath, out var resolvedReadPath))
                {
                    using var bgHost = new EditorHost();
                    if (!bgHost.LoadFromDisk(resolvedReadPath))
                        return Reply(false, new JsonObject(), "could not load background document");
                    return Reply(true, BuildMarkdownReadResult(bgHost, resolvedReadPath), string.Empty);
                }
                lock (_host.SyncRoot)
                {
                    if (_host.DocumentPath is null) return Reply(false, new JsonObject(), "no document is open");
                    return Reply(true, BuildMarkdownReadResult(_host, _host.DocumentPath), string.Empty);
                }
            }
            case "versions":
            {
                var docPath = ResolveDocPath(targetPath);
                if (docPath.Length == 0) return Reply(false, new JsonObject(), "no document is open");
                using var store = new Templnote.Store.DocumentStore();
                var list = new JsonArray();
                foreach (var v in store.Versions(docPath)) list.Add(v.ToJson());
                return Reply(true, new JsonObject { ["path"] = docPath, ["versions"] = list }, string.Empty);
            }
            case "restore_version":
            {
                var docPath = ResolveDocPath(targetPath);
                if (docPath.Length == 0) return Reply(false, new JsonObject(), "no document is open");
                var snapshotId = Json.Str(Json.Get(parameters, "snapshot_id"));
                if (snapshotId.Length == 0) return Reply(false, new JsonObject(), "missing snapshot_id");
                using var store = new Templnote.Store.DocumentStore();
                var res = store.Restore(docPath, snapshotId);
                if (!res.Ok) return Reply(false, new JsonObject(), res.Error);
                if (!IsBackgroundTarget(docPath, out _))
                {
                    _host.LoadFromDisk(docPath);
                }
                else
                {
                    BackgroundDocumentChanged?.Invoke(docPath, "restore_version");
                }
                return Reply(true, new JsonObject { ["path"] = docPath, ["revision"] = res.Value.Revision, ["restored"] = true }, string.Empty);
            }
            case "stream_start":
                return StartStream(id);
            case "stream_delta":
                lock (_streamGate)
                {
                    if (!_streaming) return Reply(false, new JsonObject(), "no active stream");
                    var delta = Json.Str(Json.Get(parameters, "text"));
                    if (delta.Length > 0)
                    {
                        _streamBuffer.Append(delta);
                        if (_streamBuffer.Length >= ImmediateFlushBytes)
                        {
                            if (!FlushStream())
                            {
                                TeardownStream();
                                return Reply(false, new JsonObject(), "stream insert failed");
                            }
                        }
                        else _flushTimer ??= new Timer(_ =>
                        {
                            lock (_streamGate)
                            {
                                if (_streaming && !FlushStream()) TeardownStream();
                            }
                        }, null, FlushIntervalMs, Timeout.Infinite);
                    }
                    return Reply(true, new JsonObject { ["buffered"] = _streamBuffer.Length }, string.Empty);
                }
            case "stream_end":
                lock (_streamGate)
                {
                    if (!_streaming) return Reply(false, new JsonObject(), "no active stream");
                    if (!FlushStream())
                    {
                        TeardownStream();
                        _host.CancelPending();
                        return Reply(false, new JsonObject(), "stream insert failed");
                    }
                    _host.AutoCommit = _autoCommitBeforeStream;
                    if (!_host.CommitPending("harness-stream"))
                    {
                        TeardownStream();
                        _host.CancelPending();
                        return Reply(false, new JsonObject(), "commit failed");
                    }
                    _streaming = false;
                    _flushTimer?.Dispose();
                    _flushTimer = null;
                    _streamBuffer.Clear();
                }
                return Reply(true, new JsonObject
                {
                    ["revision"] = _host.LoadedRevision, ["blockId"] = _streamBlockId
                }, string.Empty);
            case "cancel":
                TeardownStream();
                if (!_host.CancelPending()) return Reply(false, new JsonObject(), "could not revert stream");
                return Reply(true, new JsonObject { ["revision"] = _host.LoadedRevision }, string.Empty);
            case "grid_list":
            case "db_list":
            {
                if (_grids is null) return Reply(false, new JsonObject(), "grid service unavailable");
                var arr = new JsonArray();
                foreach (var g in _grids.ListGrids())
                {
                    var item = g.Schema.ToJson();
                    item["folder"] = g.FolderPath;
                    item["id"] = g.Schema.Id;
                    item["title"] = g.Schema.Title;
                    arr.Add(item);
                }
                return Reply(true, new JsonObject { ["grids"] = arr }, string.Empty);
            }
            case "grid_query":
            case "db_query":
            {
                if (_grids is null) return Reply(false, new JsonObject(), "grid service unavailable");
                var gridId = Json.Str(Json.Get(parameters, "grid_id"));
                if (gridId.Length == 0) gridId = Json.Str(Json.Get(parameters, "database_id"));
                var viewId = Json.Str(Json.Get(parameters, "view_id"));
                var search = Json.Str(Json.Get(parameters, "search"));
                var res = _grids.QueryGrid(gridId, viewId.Length > 0 ? viewId : null, search.Length > 0 ? search : null);
                if (res is null) return Reply(false, new JsonObject(), "grid not found");
                var rowsArr = new JsonArray();
                foreach (var r in res.Rows)
                {
                    var propsObj = new JsonObject();
                    foreach (var kv in r.Values) propsObj[kv.Key] = kv.Value;
                    rowsArr.Add(new JsonObject
                    {
                        ["path"] = r.DocPath,
                        ["relativePath"] = r.RelativePath,
                        ["rowId"] = r.RowId,
                        ["title"] = r.Title,
                        ["properties"] = propsObj
                    });
                }
                return Reply(true, new JsonObject
                {
                    ["schema"] = res.Schema.ToJson(),
                    ["activeView"] = res.ActiveView.ToJson(),
                    ["rows"] = rowsArr
                }, string.Empty);
            }
            case "grid_create_row":
            case "db_create_row":
            {
                if (_grids is null) return Reply(false, new JsonObject(), "grid service unavailable");
                var gridId = Json.Str(Json.Get(parameters, "grid_id"));
                if (gridId.Length == 0) gridId = Json.Str(Json.Get(parameters, "database_id"));
                var title = Json.Str(Json.Get(parameters, "title"));
                var props = new Dictionary<string, string>(StringComparer.Ordinal);
                if (Json.Get(parameters, "properties") is JsonObject pObj)
                {
                    foreach (var kv in pObj)
                        if (!string.IsNullOrEmpty(kv.Key) && kv.Value is not null)
                            props[kv.Key] = Json.Str(kv.Value);
                }
                var path = _grids.CreateRow(gridId, title, props);
                BackgroundDocumentChanged?.Invoke(path, "create");
                return Reply(true, new JsonObject { ["path"] = path, ["created"] = true }, string.Empty);
            }
            case "grid_update_properties":
            case "db_update_properties":
            {
                if (_grids is null) return Reply(false, new JsonObject(), "grid service unavailable");
                var relOrFull = Json.Str(Json.Get(parameters, "path"));
                var full = ResolveVaultPath(relOrFull);
                if (full is null) return Reply(false, new JsonObject(), "path escapes vault root");
                var updates = new Dictionary<string, string?>(StringComparer.Ordinal);
                if (Json.Get(parameters, "properties") is JsonObject pObj)
                {
                    foreach (var kv in pObj)
                        if (!string.IsNullOrEmpty(kv.Key))
                            updates[kv.Key] = kv.Value is null ? null : Json.Str(kv.Value);
                }
                if (!_grids.UpdateRowProperties(full, updates))
                    return Reply(false, new JsonObject(), "row document not found");
                BackgroundDocumentChanged?.Invoke(full, "update");
                return Reply(true, new JsonObject { ["path"] = full, ["updated"] = true }, string.Empty);
            }
            case "grid_update_formula":
            {
                if (_grids is null) return Reply(false, new JsonObject(), "grid service unavailable");
                var gridId = Json.Str(Json.Get(parameters, "grid_id"));
                var propId = Json.Str(Json.Get(parameters, "property_id"));
                var formula = Json.Str(Json.Get(parameters, "formula"));
                if (!_grids.SetPropertyFormula(gridId, propId, formula))
                    return Reply(false, new JsonObject(), "grid or property not found");
                return Reply(true, new JsonObject { ["updated"] = true }, string.Empty);
            }
            case "grid_update_ai_prompt":
            {
                if (_grids is null) return Reply(false, new JsonObject(), "grid service unavailable");
                var gridId = Json.Str(Json.Get(parameters, "grid_id"));
                var propId = Json.Str(Json.Get(parameters, "property_id"));
                var prompt = Json.Str(Json.Get(parameters, "prompt"));
                if (!_grids.SetPropertyAiPrompt(gridId, propId, prompt))
                    return Reply(false, new JsonObject(), "grid or property not found");
                return Reply(true, new JsonObject { ["updated"] = true }, string.Empty);
            }
            default:
                return Reply(false, new JsonObject(), "unknown method: " + method);
        }
    }

    private static IEnumerable<JsonObject> Commands(JsonObject parameters)
        => (Json.Get(parameters, "commands") as JsonArray ?? new JsonArray())
            .OfType<JsonObject>().Select(o => (JsonObject)o.DeepClone());

    private void TeardownStream()
    {
        lock (_streamGate)
        {
            _flushTimer?.Dispose();
            _flushTimer = null;
            _streamBuffer.Clear();
            _streaming = false;
            _host.IsStreaming = false;
            _host.AutoCommit = _autoCommitBeforeStream;
        }
    }

    private JsonObject StartStream(JsonNode? id)
    {
        lock (_streamGate)
        {
        if (_streaming)
        {
            TeardownStream();
            _host.CancelPending();
        }
        _flushTimer?.Dispose();
        _flushTimer = null;
        _streamBuffer.Clear();
        var lastId = string.Empty;
        lock (_host.SyncRoot)
        {
            if (_host.Session.ToJson()["blocks"] is JsonArray blocks && blocks.Count > 0)
                lastId = Json.Str(Json.Get(blocks[^1] as JsonObject, "id"));
        }
        var command = new JsonObject
        {
            ["type"] = "insertBlock",
            ["afterId"] = lastId,
            ["blockType"] = 0,
            ["text"] = string.Empty,
            ["actor"] = AgentActor.ToJson()
        };
        var previous = _host.AutoCommit;
        _host.AutoCommit = false;
        if (!_host.ApplyCommand(command))
        {
            _host.AutoCommit = previous;
            return new JsonObject { ["id"] = id?.DeepClone(), ["ok"] = false, ["error"] = "could not create stream block" };
        }
        lock (_host.SyncRoot)
        {
            if (_host.Session.ToJson()["blocks"] is JsonArray after && after.Count > 0)
                _streamBlockId = Json.Str(Json.Get(after[^1] as JsonObject, "id"));
        }
        _streamPosition = 0;
        _autoCommitBeforeStream = previous;
        _streaming = true;
        _host.IsStreaming = true;
        return new JsonObject
        {
            ["id"] = id?.DeepClone(),
            ["ok"] = true,
            ["result"] = new JsonObject { ["blockId"] = _streamBlockId, ["revision"] = _host.LoadedRevision }
        };
        }
    }

    private bool FlushStream()
    {
        if (!_streaming || _streamBuffer.Length == 0) return true;
        // The timer is one-shot; clear it so the next small delta re-arms it.
        _flushTimer?.Dispose();
        _flushTimer = null;
        var text = _streamBuffer.ToString();
        _streamBuffer.Clear();
        var command = new JsonObject
        {
            ["type"] = "insertText",
            ["blockId"] = _streamBlockId,
            ["position"] = _streamPosition,
            ["text"] = text,
            ["actor"] = AgentActor.ToJson()
        };
        if (!_host.ApplyCommand(command)) { ErrorOccurred?.Invoke("stream insert failed"); return false; }
        _streamPosition += text.Length;
        return true;
    }

    public void Stop()
    {
        _host.PatchApplied -= _onPatchApplied;
        lock (_streamGate)
        {
            _flushTimer?.Dispose();
            _flushTimer = null;
        }
        Client[] clients;
        lock (_gate)
        {
            _cancellation?.Cancel();
            _cancellation?.Dispose();
            _cancellation = null;
            _listener?.Stop();
            _listener = null;
            clients = _clients.ToArray();
            _clients.Clear();
        }
        foreach (var client in clients)
        {
            try { client.Cancellation.Cancel(); } catch (ObjectDisposedException) { }
            client.Tcp.Close();
        }
    }

    private static string? ResolveVaultPath(string targetPath) => AppPaths.ResolveVaultPath(targetPath);

    private string ResolveDocPath(string targetPath)
    {
        if (targetPath.Length > 0)
            return ResolveVaultPath(targetPath) ?? string.Empty;
        lock (_host.SyncRoot) return _host.DocumentPath ?? string.Empty;
    }

    private bool IsBackgroundTarget(string targetPath, out string resolvedPath)
    {
        resolvedPath = ResolveDocPath(targetPath);
        if (targetPath.Length == 0 || resolvedPath.Length == 0) return false;
        lock (_host.SyncRoot)
        {
            if (_host.DocumentPath is null) return true;
            return !string.Equals(Path.GetFullPath(_host.DocumentPath), resolvedPath, StringComparison.OrdinalIgnoreCase);
        }
    }

    private static bool ImportMarkdownIntoHost(EditorHost host, JsonObject parsed, JsonArray blocks, string mode, out string error, out int importedCount)
    {
        if (mode == "append")
        {
            var combined = new JsonArray();
            if (host.Session.ToJson()["blocks"] is JsonArray existing)
                foreach (var block in existing) if (block is not null) combined.Add(block.DeepClone());
            foreach (var block in blocks) if (block is not null) combined.Add(block.DeepClone());
            parsed["blocks"] = combined;
        }
        var command = new JsonObject
        {
            ["type"] = "applyJson",
            ["text"] = Json.Serialize(parsed),
            ["actor"] = AgentActor.ToJson()
        };
        importedCount = ((JsonArray)parsed["blocks"]!).Count;
        return host.ApplyCommands(new[] { command }, "harness-import", AgentActor, out error);
    }

    private static string NormalizeToMarkdown(string input)
    {
        if (string.IsNullOrWhiteSpace(input)) return string.Empty;
        var trimmed = input.TrimStart();
        if (trimmed.StartsWith('<') &&
            (trimmed.Contains("</", StringComparison.Ordinal) ||
             trimmed.Contains("<br", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<p", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<h1", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<h2", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<ul", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<ol", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<table", StringComparison.OrdinalIgnoreCase) ||
             trimmed.Contains("<div", StringComparison.OrdinalIgnoreCase)))
        {
            return HtmlToMarkdown.Convert(input);
        }
        return input;
    }

    private static bool PatchMarkdownIntoHost(EditorHost host, JsonObject parameters, out string error, out int blockCount)
    {
        error = string.Empty;
        blockCount = 0;
        var action = Json.Str(Json.Get(parameters, "action"));
        if (action.Length == 0) action = "replace_block";

        var docJson = host.Session.ToJson();
        var existing = docJson["blocks"] as JsonArray ?? new JsonArray();
        var blockId = Json.Str(Json.Get(parameters, "block_id"));
        var endBlockId = Json.Str(Json.Get(parameters, "end_block_id"));
        var idxNode = Json.Get(parameters, "index");

        int idx = -1;
        if (blockId.Length > 0)
        {
            for (var i = 0; i < existing.Count; i++)
            {
                if (existing[i] is JsonObject b && string.Equals(Json.Str(b["id"]), blockId, StringComparison.Ordinal))
                {
                    idx = i;
                    break;
                }
            }
            if (idx < 0)
            {
                error = $"block_id '{blockId}' not found";
                return false;
            }
        }
        else if (idxNode is not null && idxNode.AsValue().TryGetValue<int>(out var parsedIdx))
        {
            if (parsedIdx < 0 || parsedIdx >= existing.Count)
            {
                error = $"index {parsedIdx} out of range (0..{existing.Count - 1})";
                return false;
            }
            idx = parsedIdx;
        }
        else
        {
            error = "missing block_id or index";
            return false;
        }

        int endIdx = idx;
        if (action == "replace_range")
        {
            if (endBlockId.Length == 0)
            {
                error = "replace_range requires end_block_id";
                return false;
            }
            endIdx = -1;
            for (var i = idx; i < existing.Count; i++)
            {
                if (existing[i] is JsonObject b && string.Equals(Json.Str(b["id"]), endBlockId, StringComparison.Ordinal))
                {
                    endIdx = i;
                    break;
                }
            }
            if (endIdx < idx)
            {
                error = $"end_block_id '{endBlockId}' not found at or after block_id";
                return false;
            }
        }

        var rawInput = Json.Str(Json.Get(parameters, "markdown"));
        if (rawInput.Length == 0) rawInput = Json.Str(Json.Get(parameters, "html"));
        var newBlocks = action == "delete_block"
            ? new JsonArray()
            : MarkdownParser.Blocks(NormalizeToMarkdown(rawInput));

        var combined = new JsonArray();
        for (var i = 0; i < existing.Count; i++)
        {
            if (action == "insert_before" && i == idx)
                foreach (var nb in newBlocks) if (nb is not null) combined.Add(nb.DeepClone());

            if (action == "delete_block" && i == idx)
                continue;

            if (action == "replace_block" && i == idx)
            {
                foreach (var nb in newBlocks) if (nb is not null) combined.Add(nb.DeepClone());
                continue;
            }

            if (action == "replace_range" && i >= idx && i <= endIdx)
            {
                if (i == idx)
                    foreach (var nb in newBlocks) if (nb is not null) combined.Add(nb.DeepClone());
                continue;
            }

            if (existing[i] is not null)
                combined.Add(existing[i]!.DeepClone());

            if (action == "insert_after" && i == idx)
                foreach (var nb in newBlocks) if (nb is not null) combined.Add(nb.DeepClone());
        }

        docJson["blocks"] = combined;
        var command = new JsonObject
        {
            ["type"] = "applyJson",
            ["text"] = Json.Serialize(docJson),
            ["actor"] = AgentActor.ToJson()
        };
        blockCount = combined.Count;
        return host.ApplyCommands(new[] { command }, "harness-patch", AgentActor, out error);
    }

    private static JsonObject BuildMarkdownReadResult(EditorHost host, string path)
    {
        var docJson = host.Session.ToJson();
        var markdown = MarkdownExporter.ToMarkdown(docJson);
        var blocks = docJson["blocks"] as JsonArray ?? new JsonArray();
        var summary = new JsonArray();
        for (var i = 0; i < blocks.Count; i++)
        {
            if (blocks[i] is not JsonObject b) continue;
            var type = Json.Str(b["type"]);
            var text = Json.Str(b["text"]);
            string preview;
            if (type == "table" && b["rows"] is JsonArray rows)
            {
                int rowCount = rows.Count;
                int colCount = rows.FirstOrDefault() is JsonArray firstRow ? firstRow.Count : 0;
                var headers = rows.FirstOrDefault() is JsonArray hdrs
                    ? string.Join(" | ", hdrs.Take(4).Select(c => c is JsonObject co ? Json.Str(co["text"]) : (c?.ToString() ?? string.Empty)))
                    : string.Empty;
                preview = string.IsNullOrWhiteSpace(headers)
                    ? $"[Table {rowCount}x{colCount}]"
                    : $"[Table {rowCount}x{colCount}: {headers}]";
            }
            else if (type == "code")
            {
                var lang = Json.Str(b["language"]);
                if (lang.Length == 0) lang = Json.Str(b["lang"]);
                var firstLine = text.Split('\n', StringSplitOptions.RemoveEmptyEntries).FirstOrDefault()?.Trim() ?? string.Empty;
                preview = lang.Length > 0 ? $"[{lang}] {firstLine}" : firstLine;
            }
            else
            {
                preview = text;
            }
            if (preview.Length > 80) preview = preview[..80] + "...";
            summary.Add(new JsonObject
            {
                ["index"] = i,
                ["id"] = Json.Str(b["id"]),
                ["type"] = type,
                ["preview"] = preview
            });
        }
        return new JsonObject
        {
            ["path"] = path,
            ["revision"] = host.LoadedRevision,
            ["markdown"] = markdown,
            ["blocks"] = summary
        };
    }

    public void Dispose() => Stop();
}
