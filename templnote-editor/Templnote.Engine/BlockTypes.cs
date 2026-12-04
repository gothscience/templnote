namespace Templnote.Engine;

public enum BlockType : sbyte
{
    Paragraph = 0,
    Heading = 1,
    Bullet = 2,
    NumberedList = 3,
    Todo = 4,
    Quote = 5,
    Code = 6,
    Divider = 7,
    Image = 8,
    Toggle = 9,
    Callout = 10,
    Table = 11,
    Columns = 12,
    Column = 13,
    Math = 14,
    Diagram = 15,
    Chart = 16,
    Footnote = 17,
    Frontmatter = 18,
    Bookmark = 19,
    File = 20,
    Audio = 21,
    Video = 22,
    Embed = 23,
    TableOfContents = 24,
    Breadcrumb = 25,
    PageLink = 26,
    SyncedBlock = 27,
    GridView = 28
}

public static class BlockTypes
{
    public static bool IsValid(int value) => value >= 0 && value <= 28;

    /// <summary>Types whose formatting and metadata carry over when split.</summary>
    public static bool InheritsOnSplit(BlockType type) => type is BlockType.Bullet
        or BlockType.NumberedList or BlockType.Todo or BlockType.Quote
        or BlockType.Callout or BlockType.Toggle;

    public static string Name(BlockType type) => type switch
    {
        BlockType.Paragraph => "paragraph",
        BlockType.Heading => "heading",
        BlockType.Bullet => "bullet",
        BlockType.NumberedList => "numberedList",
        BlockType.Todo => "todo",
        BlockType.Quote => "quote",
        BlockType.Code => "code",
        BlockType.Divider => "divider",
        BlockType.Image => "image",
        BlockType.Toggle => "toggle",
        BlockType.Callout => "callout",
        BlockType.Table => "table",
        BlockType.Columns => "columns",
        BlockType.Column => "column",
        BlockType.Math => "math",
        BlockType.Diagram => "diagram",
        BlockType.Chart => "chart",
        BlockType.Footnote => "footnote",
        BlockType.Frontmatter => "frontmatter",
        BlockType.Bookmark => "bookmark",
        BlockType.File => "file",
        BlockType.Audio => "audio",
        BlockType.Video => "video",
        BlockType.Embed => "embed",
        BlockType.TableOfContents => "tableOfContents",
        BlockType.Breadcrumb => "breadcrumb",
        BlockType.PageLink => "pageLink",
        BlockType.SyncedBlock => "syncedBlock",
        BlockType.GridView => "gridView",
        _ => "paragraph"
    };

    public static BlockType FromName(string name) => name switch
    {
        "paragraph" => BlockType.Paragraph,
        "heading" => BlockType.Heading,
        "bullet" => BlockType.Bullet,
        "numberedList" => BlockType.NumberedList,
        "todo" => BlockType.Todo,
        "quote" => BlockType.Quote,
        "code" => BlockType.Code,
        "divider" => BlockType.Divider,
        "image" => BlockType.Image,
        "toggle" => BlockType.Toggle,
        "callout" => BlockType.Callout,
        "table" => BlockType.Table,
        "columns" => BlockType.Columns,
        "column" => BlockType.Column,
        "math" => BlockType.Math,
        "diagram" => BlockType.Diagram,
        "chart" => BlockType.Chart,
        "footnote" => BlockType.Footnote,
        "frontmatter" => BlockType.Frontmatter,
        "bookmark" => BlockType.Bookmark,
        "file" => BlockType.File,
        "audio" => BlockType.Audio,
        "video" => BlockType.Video,
        "embed" => BlockType.Embed,
        "tableOfContents" => BlockType.TableOfContents,
        "breadcrumb" => BlockType.Breadcrumb,
        "pageLink" => BlockType.PageLink,
        "syncedBlock" => BlockType.SyncedBlock,
        "gridView" or "databaseView" => BlockType.GridView,
        _ => BlockType.Paragraph
    };
}
