namespace Templnote.Engine;

public sealed class ChangeFeed : IDisposable
{
    private const int MaxEvents = 500;
    private readonly Queue<Event> _events = new();
    private readonly EditorSession _session;
    private bool _disposed;

    public sealed class Event
    {
        public Patch Patch { get; init; } = new();
        public bool Remote { get; init; }
    }

    public event Action<Patch, bool>? PatchSeen;
    public event Action<Patch>? AgentChange;
    public event Action? FeedChanged;

    public ChangeFeed(EditorSession session)
    {
        _session = session;
        _session.PatchApplied += OnLocalPatch;
        _session.RemoteApplied += OnRemotePatch;
    }

    private void OnLocalPatch(Patch patch) => Append(patch, false);
    private void OnRemotePatch(Patch patch) => Append(patch, true);

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _session.PatchApplied -= OnLocalPatch;
        _session.RemoteApplied -= OnRemotePatch;
        _events.Clear();
        PatchSeen = null;
        AgentChange = null;
        FeedChanged = null;
    }

    private void Append(Patch patch, bool remote)
    {
        _events.Enqueue(new Event { Patch = patch, Remote = remote });
        while (_events.Count > MaxEvents) _events.Dequeue();
        PatchSeen?.Invoke(patch, remote);
        if (patch.Actor.IsAgent) AgentChange?.Invoke(patch);
        FeedChanged?.Invoke();
    }

    public int Count => _events.Count;
    public IReadOnlyList<Event> Events => _events.ToArray();

    public IReadOnlyList<Event> Recent(int limit)
    {
        if (limit <= 0 || limit >= _events.Count) return _events.ToArray();
        return _events.Skip(_events.Count - limit).ToList();
    }

    public IReadOnlyList<Event> ByActor(string actorId)
        => _events.Where(e => e.Patch.Actor.Id == actorId).ToList();

    public void Clear()
    {
        _events.Clear();
        FeedChanged?.Invoke();
    }
}
