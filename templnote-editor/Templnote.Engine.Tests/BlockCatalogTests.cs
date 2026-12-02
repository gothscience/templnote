using Templnote.Engine;
using Xunit;

namespace Templnote.Engine.Tests;

public class BlockCatalogTests
{
    [Fact]
    public void EveryEnumValueHasExactlyOneCatalogOption()
    {
        foreach (BlockType type in Enum.GetValues<BlockType>())
        {
            var matches = BlockCatalog.All.Where(o => o.Type == type).ToList();
            Assert.NotEmpty(matches);
            if (type == BlockType.Heading)
                Assert.Equal(6, matches.Count);
            else
                Assert.Single(matches);
        }
    }

    [Fact]
    public void KeysAreUniqueAndKeyLookupRoundTrips()
    {
        Assert.Equal(BlockCatalog.All.Count, BlockCatalog.All.Select(o => o.Key).Distinct(StringComparer.Ordinal).Count());
        foreach (var option in BlockCatalog.All)
        {
            Assert.Same(option, BlockCatalog.ByKey(option.Key));
            Assert.Equal(option.Name, BlockCatalog.ByName(option.Name)?.Name);
        }
    }

    [Fact]
    public void HeadingLevelsCoverOneThroughSix()
    {
        for (var level = 1; level <= 6; ++level)
        {
            var option = BlockCatalog.ByKey($"heading:{level}");
            Assert.NotNull(option);
            Assert.Equal(level, option!.HeadingLevel);
            Assert.Equal(new string('#', level), option.Shortcut);
        }
        Assert.Equal(0, BlockCatalog.ByKey("paragraph")!.HeadingLevel);
    }

    [Fact]
    public void ColumnIsCataloguedButNotUserSelectable()
    {
        var column = BlockCatalog.ByKey("column");
        Assert.NotNull(column);
        Assert.False(column!.IsUserSelectable);
        Assert.DoesNotContain(BlockCatalog.All.Where(o => o.IsUserSelectable), o => o.Type == BlockType.Column);
        Assert.DoesNotContain(BlockCatalog.All.Where(o => o.IsUserSelectable), o => !BlockCatalog.Categories.Contains(o.Category));
    }

    [Fact]
    public void TextEditableFlagMatchesStructuralTypes()
    {
        Assert.True(BlockCatalog.ByKey("paragraph")!.IsTextEditable);
        Assert.False(BlockCatalog.ByKey("divider")!.IsTextEditable);
        Assert.False(BlockCatalog.ByKey("chart")!.IsTextEditable);
        Assert.True(BlockCatalog.ByKey("todo")!.IsTextEditable);
    }

    [Fact]
    public void StructuralFlagAndDefaultMetadata()
    {
        foreach (BlockType type in Enum.GetValues<BlockType>())
            Assert.Equal(!BlockCatalog.IsTextEditable(type), BlockCatalog.IsStructural(type));
        Assert.True(BlockCatalog.IsStructural(BlockType.Divider));
        Assert.True(BlockCatalog.IsStructural(BlockType.Table));
        Assert.False(BlockCatalog.IsStructural(BlockType.Paragraph));
        Assert.False(BlockCatalog.IsStructural(BlockType.Todo));

        Assert.Empty(BlockCatalog.DefaultMetadata(BlockType.Paragraph));
        Assert.Equal(2, BlockCatalog.DefaultMetadata(BlockType.Columns)["columns"]);
        Assert.Equal(false, BlockCatalog.DefaultMetadata(BlockType.Toggle)["collapsed"]);
        Assert.True(BlockCatalog.DefaultMetadata(BlockType.Table).ContainsKey("table"));
        var first = BlockCatalog.DefaultMetadata(BlockType.Table);
        Assert.NotSame(first, BlockCatalog.DefaultMetadata(BlockType.Table));
    }

    [Fact]
    public void ConversionHandlesTypesThatOldMappingsMissed()
    {
        Assert.Equal((int)BlockType.Math, BlockCatalog.ToInt("math"));
        Assert.Equal((int)BlockType.Diagram, BlockCatalog.ToInt("diagram"));
        Assert.Equal((int)BlockType.Chart, BlockCatalog.ToInt("chart"));
        Assert.Equal((int)BlockType.Paragraph, BlockCatalog.ToInt("not-a-type"));
        Assert.Equal("heading:3", BlockCatalog.KeyFor("heading", 3));
        Assert.Equal("paragraph", BlockCatalog.KeyFor("paragraph"));
    }

    [Fact]
    public void WrapIndexCyclesInBothDirections()
    {
        Assert.Equal(0, BlockCatalog.WrapIndex(4, 4));
        Assert.Equal(3, BlockCatalog.WrapIndex(-1, 4));
        Assert.Equal(2, BlockCatalog.WrapIndex(6, 4));
        Assert.Equal(-1, BlockCatalog.WrapIndex(0, 0));
    }

    [Fact]
    public void DocumentAppearanceAndMetadataRoundTripsJsonAndUtf8()
    {
        var doc = new Document();
        doc.AppendBlock(new Block { Id = "b1", Type = BlockType.Heading, HeadingLevel = 1, Text = "Hello" });
        doc.SetFullWidth(true);
        doc.SetCover("assets/banner.png", 0.35f);
        doc.SetPageIcon("🚀");
        doc.SetFontStyle("serif");
        doc.SetSmallText(true);
        doc.SetLocked(true);
        doc.SetPropertiesExpanded(false);
        doc.SetPageProperty("Status", "In Progress");
        doc.SetPageProperty("Tag", "Docs");

        var cloned = doc.Clone();
        Assert.True(cloned.IsFullWidth);
        Assert.Equal("assets/banner.png", cloned.CoverUrl);
        Assert.Equal(0.35f, cloned.CoverOffsetY, 2);
        Assert.Equal("🚀", cloned.PageIcon);
        Assert.Equal("serif", cloned.FontStyle);
        Assert.True(cloned.SmallText);
        Assert.True(cloned.Locked);
        Assert.False(cloned.PropertiesExpanded);
        Assert.Equal("In Progress", cloned.PageProperties["Status"]);

        var json = doc.ToJson();
        var fromJson = new Document();
        Assert.True(fromJson.FromJson(json, out var err1), err1);
        Assert.Equal("assets/banner.png", fromJson.CoverUrl);
        Assert.Equal("🚀", fromJson.PageIcon);
        Assert.Equal("serif", fromJson.FontStyle);
        Assert.True(fromJson.SmallText);
        Assert.True(fromJson.Locked);
        Assert.False(fromJson.PropertiesExpanded);
        Assert.Equal("Docs", fromJson.PageProperties["Tag"]);

        var utf8 = System.Text.Encoding.UTF8.GetBytes(json.ToJsonString());
        var fromUtf8 = new Document();
        Assert.True(fromUtf8.FromUtf8Json(utf8, out _, out _, out var err2), err2);
        Assert.Equal("assets/banner.png", fromUtf8.CoverUrl);
        Assert.Equal("🚀", fromUtf8.PageIcon);
        Assert.Equal("serif", fromUtf8.FontStyle);
        Assert.True(fromUtf8.SmallText);
        Assert.True(fromUtf8.Locked);
        Assert.False(fromUtf8.PropertiesExpanded);
        Assert.Equal("In Progress", fromUtf8.PageProperties["Status"]);
    }
}
