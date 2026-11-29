namespace Templnote.Engine;

public sealed class CapabilityGate
{
    public enum Role : byte { Owner, Editor, Viewer }
    public enum Capability : byte { EditDocument, ControlAi, ManageVersions, InvitePeers }

    private readonly Dictionary<string, Role> _roles = new(StringComparer.Ordinal);
    public event Action? RolesChanged;

    public void SetRole(string actorId, Role role)
    {
        if (_roles.GetValueOrDefault(actorId, Role.Viewer) == role) return;
        _roles[actorId] = role;
        RolesChanged?.Invoke();
    }

    public Role RoleOf(string actorId) => _roles.GetValueOrDefault(actorId, Role.Viewer);

    public bool HasCapability(string actorId, Capability capability)
        => capability switch
        {
            Capability.EditDocument => RoleOf(actorId) is Role.Owner or Role.Editor,
            _ => RoleOf(actorId) == Role.Owner
        };

    public bool Allows(Command command, out string reason)
    {
        var actorId = command.Actor.Id;
        if (actorId.Length == 0)
        {
            reason = "Actor identity is required.";
            return false;
        }
        if (command.Actor.IsAgent && !HasCapability(actorId, Capability.ControlAi))
        {
            reason = "This user cannot control AI agents.";
            return false;
        }
        if (!HasCapability(actorId, Capability.EditDocument))
        {
            reason = "This user has read-only access.";
            return false;
        }
        reason = string.Empty;
        return true;
    }
}
