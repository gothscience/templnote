using System.Text;
using Templnote.Engine;
using Xunit;

namespace Templnote.Engine.Tests;

public sealed class GridModelsTests
{
    [Fact]
    public void GridViewBlockRoundTripsJsonAndCatalog()
    {
        var option = BlockCatalog.ByKey("gridView");
        Assert.NotNull(option);
        Assert.Equal(BlockType.GridView, option.Type);
        Assert.True(BlockCatalog.IsStructural(BlockType.GridView));

        var block = Block.Create(BlockType.GridView);
        block.Metadata["gridId"] = "grid-123";
        block.Metadata["viewId"] = "board";

        var parsed = Block.FromJson(block.ToJson());
        Assert.NotNull(parsed);
        Assert.Equal(BlockType.GridView, parsed.Type);
        Assert.Equal("grid-123", parsed.Metadata["gridId"]?.ToString());
        Assert.Equal("board", parsed.Metadata["viewId"]?.ToString());
    }

    [Fact]
    public void GridSchemaEmptyAndPresetsRoundTripToJson()
    {
        var empty = GridSchema.CreateEmpty("Empty Grid");
        Assert.Single(empty.Properties);
        Assert.Equal(GridPropertyType.Title, empty.Properties[0].Type);
        Assert.Single(empty.Views);

        var schema = GridSchema.CreateWithPreset("Tasks", "task_tracker");
        var parsed = GridSchema.FromJson(schema.ToJson());

        Assert.NotNull(parsed);
        Assert.Equal(schema.Id, parsed.Id);
        Assert.Equal("Tasks", parsed.Title);
        Assert.Equal(schema.Properties.Count, parsed.Properties.Count);
        Assert.Equal(4, parsed.Views.Count);
        Assert.Contains(parsed.Views, v => v.Layout == GridViewLayout.Board);
        Assert.Contains(parsed.Views, v => v.Layout == GridViewLayout.Calendar);
    }

    [Fact]
    public void DocumentGridIdSurvivesToJsonFromUtf8AndClone()
    {
        var doc = new Document();
        doc.SetGridId("grid-tasks");
        doc.SetPageProperty("status", "in_progress");
        doc.AppendBlock(Block.Create(BlockType.Heading, "Ship feature"));

        var copy = doc.Clone();
        Assert.Equal("grid-tasks", copy.GridId);

        var bytes = Encoding.UTF8.GetBytes(doc.ToJson().ToJsonString());
        var reloaded = new Document();
        var ok = reloaded.FromUtf8Json(bytes, out _, out _, out var err);
        Assert.True(ok, err);
        Assert.Equal("grid-tasks", reloaded.GridId);
        Assert.Equal("in_progress", reloaded.PageProperties["status"]);
    }

    [Fact]
    public void DocumentRowIdSurvivesToJsonFromJsonFromUtf8AndClone()
    {
        var doc = new Document();
        doc.SetGridId("grid-tasks");
        doc.SetRowId("row-abc-123");
        doc.AppendBlock(Block.Create(BlockType.Heading, "Row"));

        Assert.Equal("row-abc-123", doc.Clone().RowId);

        var fromJson = new Document();
        Assert.True(fromJson.FromJson(doc.ToJson(), out var jsonErr), jsonErr);
        Assert.Equal("row-abc-123", fromJson.RowId);
        Assert.Equal("grid-tasks", fromJson.GridId);

        var bytes = Encoding.UTF8.GetBytes(doc.ToJson().ToJsonString());
        var fromUtf8 = new Document();
        Assert.True(fromUtf8.FromUtf8Json(bytes, out _, out _, out var utf8Err), utf8Err);
        Assert.Equal("row-abc-123", fromUtf8.RowId);
    }
}
