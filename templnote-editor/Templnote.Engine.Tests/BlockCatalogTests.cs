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
}
