using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Sync;

public sealed class SyncManager : IDisposable
{
    private const int HeaderSize = 4;
    private const uint MaxFrameSize = 4 * 1024 * 1024;
    private const int MaxOpsPerFrame = 4096;

    private sealed class Peer
    {
        public required TcpClient Client { get; init; }
        public required string Nonce { get; init; }
        public string PeerNonce { get; set; } = string.Empty;
        public bool Authenticated { get; set; }
        public int SentOps { get; set; }
        public int SentGeneration { get; set; }
        public CancellationTokenSource Cancellation { get; } = new();
        public SemaphoreSlim SendLock { get; } = new(1, 1);
        public SemaphoreSlim OpsSendLock { get; } = new(1, 1);
    }

    private readonly object _gate = new();
    private readonly int _port;
    private readonly string _host;
    private readonly List<Peer> _peers = new();
    private TcpListener? _listener;
    private CancellationTokenSource? _listenerCancellation;
    private byte[] _authToken = Array.Empty<byte>();
    private CrdtDocumentState? _state;
    private bool _stopped;

    /// <summary>Shared lock with the host so merges cannot race UI commands.</summary>
    public object Gate { get; set; } = new();

    public event Action? RunningChanged;
    public event Action? PeersChanged;
    public event Action<int>? RemoteOpsMerged;
    public event Action<string>? SyncError;

    public SyncManager(int port = 45210, string host = "127.0.0.1")
    {
        _port = port;
        _host = host;
    }

    public bool Running => _listener is not null;
    public int Port => _port;
    public int ServerPort => _listener is not null ? ((IPEndPoint)_listener.LocalEndpoint).Port : 0;
    public int PeerCount { get { lock (_gate) return _peers.Count; } }
    public int AuthenticatedPeerCount { get { lock (_gate) return _peers.Count(p => p.Authenticated); } }

    public void SetState(CrdtDocumentState? state)
    {
        lock (_gate)
        {
            _state = state;
            // A different document means previous delivery counters are stale.
            foreach (var peer in _peers) { peer.SentOps = 0; peer.SentGeneration = -1; }
        }
    }

    public void SetAuthToken(string token) => _authToken = Encoding.UTF8.GetBytes(token);

    public bool StartServer()
    {
        try
        {
            lock (_gate)
            {
                _stopped = false;
                if (_listener is not null)
                {
                    _listenerCancellation?.Cancel();
                    _listenerCancellation?.Dispose();
                    _listenerCancellation = null;
                    _listener.Stop();
                    _listener = null;
                }
                var address = string.IsNullOrEmpty(_host) ? IPAddress.Loopback : IPAddress.Parse(_host);
                var listener = new TcpListener(address, _port);
                listener.Start();
                _listener = listener;
                _listenerCancellation = new CancellationTokenSource();
                _ = Task.Run(() => AcceptLoop(listener, _listenerCancellation.Token));
            }
            RunningChanged?.Invoke();
            return true;
        }
        catch (Exception ex)
        {
            SyncError?.Invoke(ex.Message);
            return false;
        }
    }

    private async Task AcceptLoop(TcpListener listener, CancellationToken token)
    {
        try
        {
            while (!token.IsCancellationRequested)
            {
                var client = await listener.AcceptTcpClientAsync(token);
                var peer = AddPeer(client);
                _ = Task.Run(() => ReceiveLoop(peer));
                BeginHandshake(peer);
                PeersChanged?.Invoke();
            }
        }
        catch (OperationCanceledException) { }
        catch (ObjectDisposedException) { }
        catch (Exception ex) { SyncError?.Invoke(ex.Message); }
    }

    public void ConnectToPeer(string host, int port = 0)
    {
        if (_stopped || string.IsNullOrEmpty(host) || port is < 1 or > 65535)
        {
            SyncError?.Invoke("Invalid sync peer address");
            return;
        }
        _ = Task.Run(async () =>
        {
            try
            {
                var client = new TcpClient();
                await client.ConnectAsync(host, port);
                if (_stopped) { client.Dispose(); return; }
                var peer = AddPeer(client);
                _ = Task.Run(() => ReceiveLoop(peer));
                PeersChanged?.Invoke();
                BeginHandshake(peer);
            }
            catch (Exception ex) { SyncError?.Invoke(ex.Message); }
        });
    }

    private Peer AddPeer(TcpClient client)
    {
        var peer = new Peer { Client = client, Nonce = Guid.NewGuid().ToString("N") };
        lock (_gate) _peers.Add(peer);
        return peer;
    }

    private void BeginHandshake(Peer peer)
    {
        var auth = new JsonObject
        {
            ["type"] = "auth",
            ["v"] = 2,
            ["nonce"] = peer.Nonce
        };
        SendFrame(peer, Json.Serialize(auth));
    }

    private static string ChallengeMac(string first, string second)
    {
        var material = "templnote-sync-v2|" + first + "|" + second;
        return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(material))).ToLowerInvariant();
    }

    private string LocalProof(Peer peer)
    {
        if (_authToken.Length == 0) return string.Empty;
        var challenge = Encoding.ASCII.GetBytes(ChallengeMac(peer.Nonce, peer.PeerNonce));
        return Convert.ToHexString(HMACSHA256.HashData(_authToken, challenge)).ToLowerInvariant();
    }

    private string ExpectedPeerProof(Peer peer)
    {
        if (_authToken.Length == 0) return string.Empty;
        var challenge = Encoding.ASCII.GetBytes(ChallengeMac(peer.PeerNonce, peer.Nonce));
        return Convert.ToHexString(HMACSHA256.HashData(_authToken, challenge)).ToLowerInvariant();
    }

    private static bool ConstantTimeEquals(string a, string b)
    {
        var bytesA = Encoding.UTF8.GetBytes(a);
        var bytesB = Encoding.UTF8.GetBytes(b);
        return CryptographicOperations.FixedTimeEquals(bytesA, bytesB);
    }

    private void Reject(Peer peer, string reason)
    {
        SyncError?.Invoke(reason);
        bool removed;
        lock (_gate) removed = _peers.Remove(peer);
        try { peer.Cancellation.Cancel(); } catch (ObjectDisposedException) { }
        peer.Client.Close();
        if (removed) PeersChanged?.Invoke();
    }

    private bool SendFrame(Peer peer, string payload)
    {
        try { peer.SendLock.Wait(); }
        catch (ObjectDisposedException) { return false; }
        try
        {
            if (!peer.Client.Connected) return false;
            var bytes = Encoding.UTF8.GetBytes(payload);
            if (bytes.Length > MaxFrameSize) return false;
            var header = new byte[HeaderSize];
            for (var i = 0; i < HeaderSize; ++i)
                header[i] = (byte)((bytes.Length >> (8 * (HeaderSize - 1 - i))) & 0xff);
            var stream = peer.Client.GetStream();
            stream.Write(header, 0, header.Length);
            stream.Write(bytes, 0, bytes.Length);
            stream.Flush();
            return true;
        }
        catch (Exception ex) { SyncError?.Invoke(ex.Message); return false; }
        finally { try { peer.SendLock.Release(); } catch (ObjectDisposedException) { } }
    }

    private void SendOps(Peer peer)
    {
        if (!peer.Authenticated) return;
        try { peer.OpsSendLock.Wait(peer.Cancellation.Token); }
        catch (OperationCanceledException) { return; }
        catch (ObjectDisposedException) { return; }
        try
        {
            CrdtDocumentState? state;
            lock (_gate) state = _state;
            if (state is null) return;
            IReadOnlyList<Op> all;
            List<Op> pending;
            int total;
            lock (Gate)
            {
                lock (_gate)
                {
                    if (!ReferenceEquals(_state, state)) return;
                    all = state.OpSetPeek();
                    total = all.Count;
                    // Undo/redo/cancel rebuild the op set; an index cursor is invalid
                    // whenever that generation changes.
                    if (peer.SentGeneration != state.Generation)
                    {
                        peer.SentGeneration = state.Generation;
                        peer.SentOps = 0;
                    }
                    if (peer.SentOps >= total) return;
                    // Clone only the slice actually being sent.
                    pending = all.Skip(peer.SentOps).Select(o => o.Clone()).ToList();
                }
            }

            var batch = new List<JsonObject>();
            var estimated = 64;
            var allSent = true;
            void Flush()
            {
                if (batch.Count == 0) return;
                var array = new JsonArray();
                foreach (var item in batch) array.Add((JsonNode?)item);
                var message = new JsonObject { ["type"] = "ops", ["ops"] = array };
                var payload = Json.Serialize(message);
                if (Encoding.UTF8.GetByteCount(payload) <= MaxFrameSize)
                {
                    if (!SendFrame(peer, payload)) allSent = false;
                }
                else if (batch.Count == 1)
                {
                    SyncError?.Invoke("Sync op too large to transmit.");
                    allSent = false;
                }
                else
                {
                    array.Clear(); // detach items before splitting
                    var mid = batch.Count / 2;
                    var left = batch.Take(mid).ToList();
                    var right = batch.Skip(mid).ToList();
                    batch = left; Flush();
                    batch = right; Flush();
                }
                batch.Clear();
                estimated = 64;
            }

            foreach (var op in pending)
            {
                var json = op.ToJson();
                var size = Encoding.UTF8.GetByteCount(Json.Serialize(json)) + 1;
                if (batch.Count > 0 && (batch.Count >= MaxOpsPerFrame || estimated + size > MaxFrameSize)) Flush();
                batch.Add(json);
                estimated += size;
            }
            Flush();
            if (allSent)
            {
                lock (_gate)
                {
                    if (ReferenceEquals(_state, state)) peer.SentOps = total;
                }
            }
        }
        finally
        {
            try { peer.OpsSendLock.Release(); } catch (ObjectDisposedException) { }
        }
    }

    private async Task ReceiveLoop(Peer peer)
    {
        var header = new byte[HeaderSize];
        try
        {
            var stream = peer.Client.GetStream();
            while (!peer.Cancellation.IsCancellationRequested)
            {
                var headerRead = 0;
                while (headerRead < HeaderSize)
                {
                    var read = await stream.ReadAsync(header.AsMemory(headerRead, HeaderSize - headerRead), peer.Cancellation.Token);
                    if (read == 0) break;
                    headerRead += read;
                }
                if (headerRead < HeaderSize) break;
                var size = (uint)((header[0] << 24) | (header[1] << 16) | (header[2] << 8) | header[3]);
                if (size > MaxFrameSize) { Reject(peer, "Oversized sync frame"); return; }
                var payload = new byte[size];
                var offset = 0;
                while (offset < payload.Length)
                {
                    var n = await stream.ReadAsync(payload.AsMemory(offset, payload.Length - offset), peer.Cancellation.Token);
                    if (n == 0) break;
                    offset += n;
                }
                if (offset != payload.Length) break;
                var node = Json.Parse(Encoding.UTF8.GetString(payload));
                if (node is not JsonObject message) continue;
                if (!ProcessMessage(peer, message)) return;
            }
        }
        catch (OperationCanceledException) { }
        catch (ObjectDisposedException) { }
        catch (Exception ex) { SyncError?.Invoke(ex.Message); }
        finally
        {
            bool removed;
            lock (_gate) removed = _peers.Remove(peer);
            try { peer.Cancellation.Cancel(); } catch (ObjectDisposedException) { }
            peer.Cancellation.Dispose();
            peer.SendLock.Dispose();
            peer.OpsSendLock.Dispose();
            peer.Client.Close();
            if (removed) PeersChanged?.Invoke();
        }
    }

    private bool ProcessMessage(Peer peer, JsonObject message)
    {
        var type = Json.Str(Json.Get(message, "type"));
        if (type == "auth")
        {
            var peerNonce = Json.Str(Json.Get(message, "nonce"));
            if (peerNonce.Length != 32) { Reject(peer, "Invalid sync handshake nonce"); return false; }
            if (string.Equals(peerNonce, peer.Nonce, StringComparison.Ordinal))
            {
                Reject(peer, "Sync handshake nonce collision");
                return false;
            }
            if (peer.PeerNonce.Length > 0 && peer.PeerNonce != peerNonce)
            {
                Reject(peer, "Sync handshake nonce changed");
                return false;
            }
            peer.PeerNonce = peerNonce;
            var mac = Json.Str(Json.Get(message, "mac"));
            if (mac.Length == 0)
            {
                if (_authToken.Length == 0) { Reject(peer, "Sync token is not configured"); return false; }
                var reply = new JsonObject
                {
                    ["type"] = "auth",
                    ["v"] = 2,
                    ["nonce"] = peer.Nonce,
                    ["mac"] = LocalProof(peer)
                };
                SendFrame(peer, Json.Serialize(reply));
                return true;
            }
            if (!ConstantTimeEquals(mac, ExpectedPeerProof(peer)))
            {
                Reject(peer, "Sync peer failed authentication");
                return false;
            }
            if (!peer.Authenticated)
            {
                peer.Authenticated = true;
                SendOps(peer);
            }
            return true;
        }

        if (!peer.Authenticated)
        {
            Reject(peer, "Unauthenticated sync frame ignored");
            return false;
        }
        if (type != "ops") return true;
        if (Json.Get(message, "ops") is not JsonArray ops) return true;
        if (ops.Count > MaxOpsPerFrame)
        {
            SyncError?.Invoke("Sync frame contains too many operations");
            return true;
        }
        var remote = new List<Op>();
        foreach (var value in ops) remote.Add(Op.FromJson(value as JsonObject));
        CrdtDocumentState? state;
        lock (_gate) state = _state;
        if (state is null) return true;
        int added;
        lock (Gate)
        {
            lock (_gate) added = state.Merge(remote);
        }
        if (added > 0)
        {
            RemoteOpsMerged?.Invoke(added);
            Broadcast();
        }
        return true;
    }

    public void Broadcast()
    {
        if (_stopped) return;
        Peer[] peers;
        lock (_gate) peers = _peers.ToArray();
        // Never block the caller (often the UI thread) on a slow peer socket.
        foreach (var peer in peers) _ = Task.Run(() => SendOps(peer));
    }

    public void Stop()
    {
        Peer[] peers;
        lock (_gate)
        {
            _stopped = true;
            _listenerCancellation?.Cancel();
            _listenerCancellation?.Dispose();
            _listenerCancellation = null;
            _listener?.Stop();
            _listener = null;
            peers = _peers.ToArray();
            _peers.Clear();
        }
        foreach (var peer in peers)
        {
            try { peer.Cancellation.Cancel(); } catch (ObjectDisposedException) { }
            peer.Client.Close();
            peer.OpsSendLock.Dispose();
        }
        RunningChanged?.Invoke();
        PeersChanged?.Invoke();
    }

    public void Dispose() => Stop();
}
