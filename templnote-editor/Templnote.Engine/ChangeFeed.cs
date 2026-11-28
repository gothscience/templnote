namespace Templnote.Engine;

public sealed class ChangeFeed
{
    private const int MaxEvents = 500;
    private readonly List<Event> _events = new();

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
        session.PatchApplied += patch => Append(patch, false);
        session.RemoteApplied += patch => Append(patch, true);
    }

    private void Append(Patch patch, bool remote)
    {
        _events.Add(new Event { Patch = patch, Remote = remote });
        while (_events.Count > MaxEvents) _events.RemoveAt(0);
        PatchSeen?.Invoke(patch, remote);
        if (patch.Actor.IsAgent) AgentChange?.Invoke(patch);
        FeedChanged?.Invoke();
    }

    public int Count => _events.Count;
    public IReadOnlyList<Event> Events => _events;

    public IReadOnlyList<Event> Recent(int limit)
    {
        if (limit <= 0 || limit >= _events.Count) return _events;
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
