using Templnote.Core;
using Templnote.Engine;
using Templnote.Store;
using Xunit;

namespace Templnote.Core.Tests;

public sealed class GridServiceTests : IDisposable
{
    private readonly string _root;
    private readonly SearchDatabase _db;
    private readonly GridService _service;

    public GridServiceTests()
    {
        _root = Path.Combine(Path.GetTempPath(), "templnote-grid-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_root);
        _db = new SearchDatabase(Path.Combine(_root, "index.db"));
        _service = new GridService(_root, _db);
    }

    public void Dispose()
    {
        _db.Dispose();
        if (Directory.Exists(_root))
            Directory.Delete(_root, recursive: true);
    }

    [Fact]
    public void CreateQueryFilterSortAndGroupRowsWorks()
    {
        var tasksFolder = Path.Combine(_root, "Tasks");
        var schema = _service.CreateGrid(tasksFolder, "Tasks", "task_tracker");

        var p1 = _service.CreateRow(schema.Id, "Beta Task", new() { ["status"] = "todo", ["due"] = "2026-12-10" });
        var p2 = _service.CreateRow(schema.Id, "Alpha Task", new() { ["status"] = "done", ["due"] = "2026-12-05" });

        var all = _service.QueryGrid(schema.Id, "board");
        Assert.NotNull(all);
        Assert.Equal(2, all.Rows.Count);
        Assert.Contains(all.Groups, g => g.Key == "todo" && g.Rows.Count == 1);
        Assert.Contains(all.Groups, g => g.Key == "done" && g.Rows.Count == 1);

        var filtered = _service.QueryGrid(schema.Id, "table",
            extraFilters: [new GridFilterRule("status", "equals", "done")]);
        Assert.NotNull(filtered);
        Assert.Single(filtered.Rows);
        Assert.Equal("Alpha Task", filtered.Rows[0].Title);

        _service.UpdateRowProperties(p1, new Dictionary<string, string?> { ["status"] = "done" });
        var afterUpdate = _service.QueryGrid(schema.Id, "table",
            extraFilters: [new GridFilterRule("status", "equals", "done")],
            extraSorts: [new GridSortRule("title", Descending: false)]);
        Assert.NotNull(afterUpdate);
        Assert.Equal(2, afterUpdate.Rows.Count);
        Assert.Equal("Alpha Task", afterUpdate.Rows[0].Title);
        Assert.Equal("Beta Task", afterUpdate.Rows[1].Title);
    }

    [Fact]
    public void TwoWayRelationsAndRollupsCalculateCorrectly()
    {
        var projectsDir = Path.Combine(_root, "Projects");
        var tasksDir = Path.Combine(_root, "Tasks");
        var projects = _service.CreateGrid(projectsDir, "Projects");
        var tasks = _service.CreateGrid(tasksDir, "Tasks");

        projects.Properties.Add(new GridPropertyDefinition(
            "tasks_rel", "Tasks", GridPropertyType.Relation,
            Relation: new GridRelationConfig(tasks.Id, "project_rel")));
        projects.Properties.Add(new GridPropertyDefinition(
            "done_pct", "Done %", GridPropertyType.Rollup,
            Rollup: new GridRollupConfig("tasks_rel", "completed", "percent_checked")));
        _service.SaveSchema(projectsDir, projects);

        tasks.Properties.Add(new GridPropertyDefinition(
            "project_rel", "Project", GridPropertyType.Relation,
            Relation: new GridRelationConfig(projects.Id, "tasks_rel")));
        tasks.Properties.Add(new GridPropertyDefinition("completed", "Completed", GridPropertyType.Checkbox));
        _service.SaveSchema(tasksDir, tasks);

        var projPath = _service.CreateRow(projects.Id, "Templnote v2");
        var t1 = _service.CreateRow(tasks.Id, "Build Grid", new() { ["completed"] = "true" });
        var t2 = _service.CreateRow(tasks.Id, "Write Docs", new() { ["completed"] = "false" });

        _service.UpdateRowProperties(projPath, new Dictionary<string, string?>
        {
            ["tasks_rel"] = $"[\"{t1.Replace("\\", "\\\\")}\",\"{t2.Replace("\\", "\\\\")}\"]"
        });

        var q = _service.QueryGrid(projects.Id, "table");
        Assert.NotNull(q);
        Assert.Single(q.Rows);
        Assert.Equal("50%", q.Rows[0].Values["done_pct"]);

        var t1Row = _service.QueryGrid(tasks.Id, "table")!.Rows.First(r => r.Title == "Build Grid");
        var linkedProjects = GridService.ParseStringArray(t1Row.Values["project_rel"]);
        var projDoc = LoadDoc(projPath);
        Assert.Contains(GridRefs.ForRow(projDoc.RowId!), linkedProjects);
    }

    [Fact]
    public void RenameGridFolderRenameRowAddViewAndDeleteRowWork()
    {
        var oldDir = Path.Combine(_root, "New grid");
        var schema = _service.CreateGrid(oldDir, "New grid", "task_tracker");
        var rowPath = _service.CreateRow(schema.Id, "Draft item", new() { ["status"] = "todo" });

        var newRowPath = _service.RenameRowFile(rowPath, "Ship Launch");
        Assert.True(File.Exists(newRowPath));
        Assert.False(File.Exists(rowPath));
        Assert.EndsWith("ship-launch.templnote", newRowPath, StringComparison.OrdinalIgnoreCase);

        Assert.True(_service.RenameGridFolder(schema.Id, "Launch Tracker", out var fromDir, out var toDir));
        Assert.False(Directory.Exists(fromDir));
        Assert.True(Directory.Exists(toDir));
        Assert.Equal("Launch Tracker", _service.GetGrid(schema.Id)!.Schema.Title);

        var newViewId = _service.AddView(schema.Id, GridViewLayout.Board);
        Assert.NotNull(newViewId);
        Assert.True(_service.ToggleViewSort(schema.Id, newViewId, "title"));
        Assert.True(_service.SetViewFilter(schema.Id, newViewId, new GridFilterRule("status", "equals", "todo")));
        var queried = _service.QueryGrid(schema.Id, newViewId);
        Assert.NotNull(queried);
        Assert.Single(queried.Rows);

        Assert.True(_service.DeleteRow(queried.Rows[0].DocPath));
        Assert.Empty(_service.QueryGrid(schema.Id, newViewId)!.Rows);
    }

    [Fact]
    public void RelationValuesUseStableRowIdsAndSurviveRowRename()
    {
        var (projects, tasks, projectsDir, tasksDir) = CreateLinkedGrids();
        var projPath = _service.CreateRow(projects.Id, "Project One");
        var taskPath = _service.CreateRow(tasks.Id, "Task One", new() { ["completed"] = "true" });

        _service.UpdateRowProperties(projPath, new Dictionary<string, string?>
        {
            ["tasks_rel"] = GridService.SerializeStringArray([taskPath])
        });

        var projDoc = LoadDoc(projPath);
        var refs = GridService.ParseStringArray(projDoc.PageProperties["tasks_rel"]);
        Assert.Single(refs);
        Assert.StartsWith("tnrow:", refs[0]);

        var renamed = _service.RenameRowFile(taskPath, "Task One Renamed");
        Assert.True(File.Exists(renamed));

        var q = _service.QueryGrid(projects.Id, "table");
        Assert.NotNull(q);
        Assert.Equal("1", q.Rows[0].Values["task_count"]);
    }

    [Fact]
    public void DeletingRowRemovesForwardAndBackRelationReferences()
    {
        var (projects, tasks, _, _) = CreateLinkedGrids();
        var projPath = _service.CreateRow(projects.Id, "Project One");
        var taskPath = _service.CreateRow(tasks.Id, "Task One");

        _service.UpdateRowProperties(projPath, new Dictionary<string, string?>
        {
            ["tasks_rel"] = GridService.SerializeStringArray([taskPath])
        });

        var taskRow = _service.QueryGrid(tasks.Id, "table")!.Rows.Single();
        Assert.NotEmpty(GridService.ParseStringArray(taskRow.Values["project_rel"]));

        _service.DeleteRow(projPath);

        var afterDelete = _service.QueryGrid(tasks.Id, "table")!.Rows.Single();
        Assert.False(afterDelete.Values.TryGetValue("project_rel", out var afterRaw) && afterRaw.Length > 0);
        Assert.Empty(LoadDoc(taskPath).PageProperties.GetValueOrDefault("project_rel", string.Empty));
    }

    [Fact]
    public void DeletingGridFolderCleansReferencesFromOtherGrids()
    {
        var (projects, tasks, _, tasksDir) = CreateLinkedGrids();
        var projPath = _service.CreateRow(projects.Id, "Project One");
        var taskPath = _service.CreateRow(tasks.Id, "Task One");
        _service.UpdateRowProperties(projPath, new Dictionary<string, string?>
        {
            ["tasks_rel"] = GridService.SerializeStringArray([taskPath])
        });

        // Mirrors the app: the folder is recycled first, then the index is purged.
        Directory.Delete(tasksDir, recursive: true);
        _service.DeleteGridByFolder(tasksDir);

        var projDoc = LoadDoc(projPath);
        Assert.Empty(GridService.ParseStringArray(projDoc.PageProperties.GetValueOrDefault("tasks_rel", string.Empty)));
        var q = _service.QueryGrid(projects.Id, "table");
        Assert.NotNull(q);
        Assert.Equal("0", q.Rows[0].Values["task_count"]);
    }

    [Fact]
    public void DuplicatePropertyCopiesOptionsFormulaAndConfig()
    {
        var folder = Path.Combine(_root, "Dup");
        var schema = _service.CreateGrid(folder, "Dup", "task_tracker");
        var original = schema.FindProperty("status")!;
        var copy = _service.DuplicateProperty(schema.Id, original.Id);

        Assert.NotNull(copy);
        Assert.NotEqual(original.Id, copy.Id);
        Assert.Equal(original.Type, copy.Type);
        Assert.Equal(original.Options!.Count, copy.Options!.Count);
        Assert.Equal(original.Options[0].Name, copy.Options[0].Name);

        // Mutating the copy's options must not touch the original schema object.
        copy.Options[0] = copy.Options[0] with { Name = "Changed" };
        Assert.NotEqual("Changed", original.Options[0].Name);
    }

    private (GridSchema Projects, GridSchema Tasks, string ProjectsDir, string TasksDir) CreateLinkedGrids()
    {
        var projectsDir = Path.Combine(_root, "Projects");
        var tasksDir = Path.Combine(_root, "Tasks");
        var projects = _service.CreateGrid(projectsDir, "Projects");
        var tasks = _service.CreateGrid(tasksDir, "Tasks");

        projects.Properties.Add(new GridPropertyDefinition(
            "tasks_rel", "Tasks", GridPropertyType.Relation,
            Relation: new GridRelationConfig(tasks.Id, "project_rel")));
        projects.Properties.Add(new GridPropertyDefinition(
            "task_count", "Task Count", GridPropertyType.Rollup,
            Rollup: new GridRollupConfig("tasks_rel", "completed", "count")));
        _service.SaveSchema(projectsDir, projects);

        tasks.Properties.Add(new GridPropertyDefinition(
            "project_rel", "Project", GridPropertyType.Relation,
            Relation: new GridRelationConfig(projects.Id, "tasks_rel")));
        tasks.Properties.Add(new GridPropertyDefinition("completed", "Completed", GridPropertyType.Checkbox));
        _service.SaveSchema(tasksDir, tasks);

        return (projects, tasks, projectsDir, tasksDir);
    }

    [Fact]
    public void FormulaPropertiesEvaluateOnQuery()
    {
        var folder = Path.Combine(_root, "Formula");
        var schema = _service.CreateGrid(folder, "Formula");
        schema.Properties.Add(new GridPropertyDefinition("qty", "Qty", GridPropertyType.Number));
        schema.Properties.Add(new GridPropertyDefinition("price", "Price", GridPropertyType.Number));
        schema.Properties.Add(new GridPropertyDefinition(
            "total", "Total", GridPropertyType.Formula,
            Formula: "prop(\"Qty\") * prop(\"Price\")"));
        schema.Properties.Add(new GridPropertyDefinition(
            "label", "Label", GridPropertyType.Formula,
            Formula: "concat(prop(\"Total\"), \" units\")"));
        _service.SaveSchema(folder, schema);

        _service.CreateRow(schema.Id, "Widget", new() { ["qty"] = "3", ["price"] = "2.5" });
        _service.CreateRow(schema.Id, "Empty", new() { ["qty"] = "", ["price"] = "" });

        var result = _service.QueryGrid(schema.Id, "table");
        Assert.NotNull(result);
        var widget = result.Rows.Single(r => r.Title == "Widget");
        Assert.Equal("7.5", widget.Values["total"]);
        Assert.Equal("7.5 units", widget.Values["label"]);
        var empty = result.Rows.Single(r => r.Title == "Empty");
        Assert.Equal("0", empty.Values["total"]);
    }

    [Fact]
    public void FormulaParserRejectsIncompleteExpressionsWithoutThrowing()
    {
        Assert.False(GridFormula.TryEvaluate("if(", _ => null, out var result));
        Assert.Equal(string.Empty, result);
        Assert.True(GridFormula.TryEvaluate("1 + 2", _ => null, out result));
        Assert.Equal("3", result);
    }

    [Fact]
    public void PropertyFormulaAndAiPromptCanBeUpdated()
    {
        var folder = Path.Combine(_root, "FormulaConfig");
        var schema = _service.CreateGrid(folder, "FormulaConfig");
        var formula = _service.AddProperty(schema.Id, "Calculated", GridPropertyType.Formula);
        var text = _service.AddProperty(schema.Id, "Summary", GridPropertyType.Text);
        Assert.NotNull(formula);
        Assert.NotNull(text);

        Assert.True(_service.SetPropertyFormula(schema.Id, formula!.Id, "1 + 2"));
        Assert.True(_service.SetPropertyAiPrompt(schema.Id, text!.Id, "Summarize this row"));

        var reloaded = _service.GetGrid(schema.Id)!.Schema;
        Assert.Equal("1 + 2", reloaded.FindProperty(formula.Id)!.Formula);
        Assert.Equal("Summarize this row", reloaded.FindProperty(text.Id)!.AiAutofillPrompt);
    }

    [Fact]
    public void FormulaSupportsTextDateAndLogicHelpers()
    {
        string Resolve(string name) => name switch
        {
            "Status" => "In Progress",
            "Due" => "2026-12-10",
            _ => string.Empty
        };

        Assert.Equal("1", GridFormula.Evaluate(
            "if(prop(\"Status\") = \"In Progress\", 1, 0)", Resolve));
        Assert.Equal("IN PROGRESS", GridFormula.Evaluate("upper(prop(\"Status\"))", Resolve));
        Assert.Equal("2026", GridFormula.Evaluate("formatDate(prop(\"Due\"), \"yyyy\")", Resolve));
        Assert.Equal("true", GridFormula.Evaluate("contains(prop(\"Status\"), \"progress\")", Resolve));
        Assert.Equal("yes", GridFormula.Evaluate(
            "if(and(prop(\"Status\") = \"In Progress\", not(empty(prop(\"Due\")))), \"yes\", \"no\")", Resolve));
        Assert.Equal("3.14", GridFormula.Evaluate("format(3.14159, 2)", Resolve));
        Assert.Equal("abc", GridFormula.Evaluate("regexReplace(\"a-b-c\", \"-\", \"\")", Resolve));
    }

    [Fact]
    public void FilterConjunctionOrAndDateOperatorsWork()
    {
        var tasksFolder = Path.Combine(_root, "Tasks");
        var schema = _service.CreateGrid(tasksFolder, "Tasks", "task_tracker");

        _service.CreateRow(schema.Id, "Alpha", new() { ["status"] = "done", ["due"] = "2026-12-05" });
        _service.CreateRow(schema.Id, "Beta", new() { ["status"] = "todo", ["due"] = "2026-12-10" });

        // OR: status=done matches Alpha; due after 2026-12-07 matches Beta.
        _service.SetViewFilters(schema.Id, "table", new[]
        {
            new GridFilterRule("status", "equals", "done"),
            new GridFilterRule("due", "after", "2026-12-07")
        }, "or");
        var orResult = _service.QueryGrid(schema.Id, "table");
        Assert.NotNull(orResult);
        Assert.Equal(2, orResult.Rows.Count);

        // AND: no row satisfies both.
        _service.SetViewFilters(schema.Id, "table", new[]
        {
            new GridFilterRule("status", "equals", "done"),
            new GridFilterRule("due", "after", "2026-12-07")
        }, "and");
        var andResult = _service.QueryGrid(schema.Id, "table");
        Assert.NotNull(andResult);
        Assert.Empty(andResult.Rows);

        // Single date rule: on or before matches Alpha only.
        _service.SetViewFilters(schema.Id, "table", new[]
        {
            new GridFilterRule("due", "on_or_before", "2026-12-07")
        }, "and");
        var dateResult = _service.QueryGrid(schema.Id, "table");
        Assert.NotNull(dateResult);
        var only = Assert.Single(dateResult.Rows);
        Assert.Equal("Alpha", only.Title);
    }

    [Fact]
    public void TemplateSaveAndCreateRowWorks()
    {
        var tasksFolder = Path.Combine(_root, "Tasks");
        var schema = _service.CreateGrid(tasksFolder, "Tasks", "task_tracker");
        var sourcePath = _service.CreateRow(schema.Id, "Source Row", new() { ["status"] = "todo" });

        var template = _service.SaveTemplateFromRow(schema.Id, sourcePath, "My Template");
        Assert.NotNull(template);
        Assert.Equal("My Template", template!.Name);
        Assert.Equal(2, template.Blocks.Count);

        Assert.Single(_service.GetGrid(schema.Id)!.Schema.Templates);

        var newPath = _service.CreateRowFromTemplate(schema.Id, template.Id, "New Row");
        Assert.True(File.Exists(newPath));
        var doc = LoadDoc(newPath);
        Assert.Equal("New Row", doc.Blocks[0].Text);
        Assert.Equal(schema.Id, doc.GridId);

        Assert.True(_service.DeleteTemplate(schema.Id, template.Id));
        Assert.Empty(_service.GetGrid(schema.Id)!.Schema.Templates);
    }

    private static Document LoadDoc(string path)
    {
        var doc = new Document();
        Assert.True(doc.FromUtf8Json(File.ReadAllBytes(path), out _, out _, out var error), error);
        return doc;
    }
}
