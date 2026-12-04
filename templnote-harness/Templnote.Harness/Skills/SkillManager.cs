using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Harness.Skills;

public sealed record SkillDefinition(string Name, string Description, string Instructions);

public static class SkillManager
{
    public static string SkillsDirectory() => Path.Combine(AppPaths.ConfigDirectory(), "skills");

    private static readonly SkillDefinition[] BuiltInSkills =
    [
        new(
            "note-structuring",
            "Turn rough notes, transcripts, or HTML into clean headings, callouts, tables, and checklists.",
            """
            # Note Structuring Workflow
            1. Inspect the target note with `read_document` or `read_active_context` first.
            2. Organize content into a clear hierarchy: H1 title, H2 major sections, H3 subsections.
            3. Convert action items into `- [ ]` task checkboxes, comparisons into Markdown tables, and key takeaways into bullet lists or blockquotes.
            4. Write back cleanly using `write_markdown` (or `edit_blocks` for partial updates). You may pass clean Markdown or HTML; Templnote normalizes it automatically.
            5. Reply concisely summarizing what changed—do not echo the entire note in chat.
            """),
        new(
            "vault-research",
            "Search across the vault, cross-reference notes, and synthesize a cited summary.",
            """
            # Vault Research Workflow
            1. Start with `search_vault` and `list_items` to discover relevant notes.
            2. Read only the promising notes using `read_document` (clean Markdown).
            3. Synthesize findings with explicit references to source note titles/paths.
            4. If asked to save the research, create a new note with `create_document` and populate it via `write_markdown`.
            """),
        new(
            "meeting-notes",
            "Extract decisions, owners, and action items from raw meeting notes into a structured template.",
            """
            # Meeting Notes Workflow
            1. Read the raw notes or selection.
            2. Structure the output into:
               - **Summary** (2-3 sentences)
               - **Key Decisions** (bullet list)
               - **Action Items** (`- [ ] [Owner] Task — Due date if mentioned`)
               - **Open Questions**
            3. Apply to the note with `write_markdown` or `edit_blocks`.
            """),
        new(
            "surgical-editor",
            "Make targeted, minimal edits to specific blocks without rewriting the whole document.",
            """
            # Surgical Editor Workflow
            1. Call `read_document` to get the current Markdown and block `id` / `index` list.
            2. Identify the exact `block_id` (or `index`) to modify.
            3. Use `edit_blocks` with `replace_block`, `insert_after`, `insert_before`, `delete_block`, or `replace_range` to change only what was requested.
            4. Never rewrite unrelated sections of the document.
            """),
        new(
            "vault-organizer",
            "Audit folders and notes, propose clean organization, and move or rename items safely.",
            """
            # Vault Organizer Workflow
            1. Inspect the vault structure with `list_items`.
            2. Group related notes into clear folders using `create_folder`, `move_item`, and `rename_item`.
            3. Keep filenames concise and descriptive. Confirm or summarize all moves clearly.
            """)
    ];

    private static readonly System.Collections.Concurrent.ConcurrentDictionary<string, byte> s_seededDirs =
        new(StringComparer.OrdinalIgnoreCase);

    public static void EnsureBuiltInSkillsOnDisk()
    {
        try
        {
            var dir = SkillsDirectory();
            if (s_seededDirs.ContainsKey(dir) && Directory.Exists(dir)) return;
            Directory.CreateDirectory(dir);
            foreach (var skill in BuiltInSkills)
            {
                var skillDir = Path.Combine(dir, skill.Name);
                var skillFile = Path.Combine(skillDir, "SKILL.md");
                if (!File.Exists(skillFile))
                {
                    Directory.CreateDirectory(skillDir);
                    var content = $"---\nname: {skill.Name}\ndescription: {skill.Description}\n---\n\n{skill.Instructions}\n";
                    File.WriteAllText(skillFile, content);
                }
            }
            s_seededDirs.TryAdd(dir, 0);
        }
        catch { }
    }

    public static IReadOnlyList<SkillDefinition> ListSkills()
    {
        EnsureBuiltInSkillsOnDisk();
        var map = new Dictionary<string, SkillDefinition>(StringComparer.OrdinalIgnoreCase);
        foreach (var s in BuiltInSkills) map[s.Name] = s;

        try
        {
            var dir = SkillsDirectory();
            if (Directory.Exists(dir))
            {
                foreach (var sub in Directory.GetDirectories(dir))
                {
                    var file = Path.Combine(sub, "SKILL.md");
                    if (!File.Exists(file)) continue;
                    var parsed = ParseSkillFile(Path.GetFileName(sub), File.ReadAllText(file));
                    if (parsed is not null) map[parsed.Name] = parsed;
                }
            }
        }
        catch { }

        return map.Values.OrderBy(s => s.Name, StringComparer.OrdinalIgnoreCase).ToArray();
    }

    public static SkillDefinition? LoadSkill(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return null;
        return ListSkills().FirstOrDefault(s => string.Equals(s.Name, name.Trim(), StringComparison.OrdinalIgnoreCase));
    }

    public static JsonObject ListSkillsJson()
    {
        var arr = new JsonArray();
        foreach (var s in ListSkills())
            arr.Add(new JsonObject { ["name"] = s.Name, ["description"] = s.Description });
        return new JsonObject { ["skills"] = arr };
    }

    private static SkillDefinition? ParseSkillFile(string fallbackName, string raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return null;
        var name = fallbackName;
        var desc = string.Empty;
        var body = raw.Trim();

        if (body.StartsWith("---", StringComparison.Ordinal))
        {
            var end = body.IndexOf("\n---", 3, StringComparison.Ordinal);
            if (end > 3)
            {
                var frontmatter = body[3..end];
                body = body[(end + 4)..].Trim();
                foreach (var line in frontmatter.Split('\n'))
                {
                    var colon = line.IndexOf(':');
                    if (colon <= 0) continue;
                    var k = line[..colon].Trim();
                    var v = line[(colon + 1)..].Trim();
                    if (k.Equals("name", StringComparison.OrdinalIgnoreCase) && v.Length > 0) name = v;
                    else if (k.Equals("description", StringComparison.OrdinalIgnoreCase)) desc = v;
                }
            }
        }
        return new SkillDefinition(name, desc, body);
    }
}
