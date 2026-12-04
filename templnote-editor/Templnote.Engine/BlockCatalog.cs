namespace Templnote.Engine;

/// <summary>
/// One user-facing block type. <see cref="Key"/> is the stable identifier used
/// by the command menu, the formatting toolbar and markdown auto-formatting, so
/// those surfaces never need their own copy of the type list.
/// </summary>
public sealed record BlockOption(
    string Key,
    BlockType Type,
    string Label,
    string Marker,
    string Shortcut,
    string Category,
    int HeadingLevel = 0,
    string[]? Aliases = null)
{
    public string Name => BlockTypes.Name(Type);

    /// <summary>Column blocks are children of a columns layout, not choices.</summary>
    public bool IsUserSelectable => Type != BlockType.Column;

    public bool IsTextEditable => BlockCatalog.IsTextEditable(Type);

    public IEnumerable<string> SearchTerms
    {
        get
        {
            yield return Label;
            yield return Key;
            yield return Name;
            if (Shortcut.Length > 0) yield return Shortcut;
            if (Aliases is null) yield break;
            foreach (var alias in Aliases) yield return alias;
        }
    }
}

/// <summary>
/// The single catalogue of block types shared by the editor surfaces. Adding a
/// block type here makes it available to the slash menu, the toolbar and the
/// markdown shortcuts without touching any of them.
/// </summary>
public static class BlockCatalog
{
    public const string BasicCategory = "Basic blocks";
    public const string MediaCategory = "Media & data";
    public const string NavigationCategory = "Navigation & structure";

    private static readonly BlockOption[] Options = BuildOptions();

    public static IReadOnlyList<BlockOption> All => Options;

    public static IReadOnlyList<string> Categories { get; } = [BasicCategory, MediaCategory, NavigationCategory];

    public static BlockOption? ByKey(string key)
        => Array.Find(Options, o => string.Equals(o.Key, key, StringComparison.Ordinal));

    public static BlockOption? ByName(string name)
        => Array.Find(Options, o => string.Equals(o.Name, name, StringComparison.Ordinal));

    public static string KeyFor(string name, int headingLevel = 0)
        => headingLevel > 0 && string.Equals(name, "heading", StringComparison.Ordinal)
            ? $"heading:{Math.Clamp(headingLevel, 1, 6)}"
            : name;

    public static int ToInt(string name) => (int)BlockTypes.FromName(name);

    /// <summary>Structural blocks have no editable text layer.</summary>
    public static bool IsTextEditable(BlockType type) => type is not (
        BlockType.Divider or BlockType.Image or BlockType.Table or BlockType.Columns
        or BlockType.Column or BlockType.Math or BlockType.Diagram or BlockType.Chart
        or BlockType.Bookmark or BlockType.File or BlockType.Audio or BlockType.Video or BlockType.Embed
        or BlockType.TableOfContents or BlockType.Breadcrumb or BlockType.PageLink or BlockType.SyncedBlock
        or BlockType.GridView);

    /// <summary>Structural blocks have no editable text layer.</summary>
    public static bool IsStructural(BlockType type) => !IsTextEditable(type);

    /// <summary>A fresh set of default metadata for the given block type.</summary>
    public static IReadOnlyDictionary<string, object?> DefaultMetadata(BlockType type)
        => Block.MetadataFor(type);

    /// <summary>Modulo wrap used by both arrow navigation and list scrolling.</summary>
    public static int WrapIndex(int index, int count)
        => count <= 0 ? -1 : ((index % count) + count) % count;

    private static BlockOption[] BuildOptions()
    {
        var options = new List<BlockOption>
        {
            new("paragraph", BlockType.Paragraph, "Text", "T", "", BasicCategory,
                Aliases: ["text", "plain", "p"]),
        };
        for (var level = 1; level <= 6; ++level)
        {
            options.Add(new BlockOption(
                $"heading:{level}", BlockType.Heading, $"Heading {level}", $"H{level}",
                new string('#', level), BasicCategory, level,
                [$"h{level}", "heading", "title"]));
        }
        options.AddRange(
        [
            new("bullet", BlockType.Bullet, "Bulleted list", "•", "-", BasicCategory,
                Aliases: ["unordered", "ul", "list"]),
            new("numberedList", BlockType.NumberedList, "Numbered list", "1.", "1.", BasicCategory,
                Aliases: ["ordered", "ol", "list"]),
            new("todo", BlockType.Todo, "To-do list", "✓", "[]", BasicCategory,
                Aliases: ["task", "checkbox", "check", "todo"]),
            new("quote", BlockType.Quote, "Quote", "❝", ">", BasicCategory,
                Aliases: ["blockquote", "cite"]),
            new("toggle", BlockType.Toggle, "Toggle list", "›", "", BasicCategory,
                Aliases: ["collapsible", "fold", "details"]),
            new("callout", BlockType.Callout, "Callout", "!", "[!NOTE]", BasicCategory,
                Aliases: ["note", "info", "admonition"]),
            new("code", BlockType.Code, "Code", "</>", "```", BasicCategory,
                Aliases: ["snippet", "fence", "code block"]),
            new("divider", BlockType.Divider, "Divider", "—", "---", BasicCategory,
                Aliases: ["rule", "separator", "hr"]),
            new("image", BlockType.Image, "Image", "▣", "", MediaCategory,
                Aliases: ["picture", "photo"]),
            new("bookmark", BlockType.Bookmark, "Web bookmark", "🔖", "", MediaCategory,
                Aliases: ["url", "link", "preview", "web"]),
            new("file", BlockType.File, "File", "📎", "", MediaCategory,
                Aliases: ["attachment", "pdf", "doc"]),
            new("audio", BlockType.Audio, "Audio", "♪", "", MediaCategory,
                Aliases: ["sound", "mp3", "music", "voice"]),
            new("video", BlockType.Video, "Video", "▶", "", MediaCategory,
                Aliases: ["movie", "mp4", "youtube", "clip"]),
            new("embed", BlockType.Embed, "Embed", "◱", "", MediaCategory,
                Aliases: ["iframe", "figma", "codepen", "tweet"]),
            new("table", BlockType.Table, "Table", "▦", "", MediaCategory,
                Aliases: ["grid", "spreadsheet"]),
            new("gridView", BlockType.GridView, "Grid", "⊞", "", MediaCategory,
                Aliases: ["grid", "kanban", "board", "collection", "tracker"]),
            new("columns", BlockType.Columns, "Columns", "◫", "", NavigationCategory,
                Aliases: ["layout", "split"]),
            new("column", BlockType.Column, "Column", "▯", "", NavigationCategory,
                Aliases: ["cell"]),
            new("tableOfContents", BlockType.TableOfContents, "Table of contents", "☰", "", NavigationCategory,
                Aliases: ["toc", "outline", "headings", "index"]),
            new("breadcrumb", BlockType.Breadcrumb, "Breadcrumb", "›", "", NavigationCategory,
                Aliases: ["path", "hierarchy", "nav"]),
            new("pageLink", BlockType.PageLink, "Sub-page", "📄", "", NavigationCategory,
                Aliases: ["page", "subpage", "child", "link"]),
            new("syncedBlock", BlockType.SyncedBlock, "Synced block", "⟳", "", NavigationCategory,
                Aliases: ["synced", "mirror", "reusable", "global"]),
            new("math", BlockType.Math, "Math", "ƒ", "", MediaCategory,
                Aliases: ["latex", "formula", "equation"]),
            new("diagram", BlockType.Diagram, "Diagram", "◇", "", MediaCategory,
                Aliases: ["mermaid", "flowchart"]),
            new("chart", BlockType.Chart, "Chart", "▤", "", MediaCategory,
                Aliases: ["plot", "graph"]),
            new("footnote", BlockType.Footnote, "Footnote", "[^1]", "[^1]: ", BasicCategory,
                Aliases: ["fn"]),
            new("frontmatter", BlockType.Frontmatter, "Frontmatter", "---", "---", BasicCategory,
                Aliases: ["yaml", "meta"]),
        ]);
        return options.ToArray();
    }
}
