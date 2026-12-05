using System.Text.Json.Nodes;

namespace Templnote.Engine;

/// <summary>
/// Stable references used inside relation properties. Row ids are globally unique,
/// so a relation value survives row renames, folder moves, and re-indexing.
/// Legacy values are absolute document paths and are still accepted by the resolver.
/// </summary>
public static class GridRefs
{
    public const string RowPrefix = "tnrow:";

    public static string ForRow(string rowId)
        => RowPrefix + (rowId ?? string.Empty).Trim();

    public static bool IsRowRef(string? value)
        => value is not null && value.StartsWith(RowPrefix, StringComparison.Ordinal);

    public static bool TryGetRowId(string? value, out string rowId)
    {
        rowId = string.Empty;
        if (!IsRowRef(value)) return false;
        rowId = value![RowPrefix.Length..].Trim();
        return rowId.Length > 0;
    }
}

public enum GridPropertyType
{
    Title,
    Text,
    Number,
    Select,
    MultiSelect,
    Status,
    Date,
    Checkbox,
    Url,
    Email,
    Phone,
    Files,
    Relation,
    Rollup,
    Formula,
    CreatedTime,
    LastEditedTime
}

public enum GridViewLayout
{
    Table,
    Board,
    List,
    Gallery,
    Calendar,
    Timeline,
    Chart
}

public sealed record GridSelectOption(string Id, string Name, string Color)
{
    public JsonObject ToJson() => new()
    {
        ["id"] = Id,
        ["name"] = Name,
        ["color"] = Color
    };

    public static GridSelectOption? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var id = Json.Str(Json.Get(obj, "id"));
        var name = Json.Str(Json.Get(obj, "name"));
        if (id.Length == 0 && name.Length == 0) return null;
        var color = Json.Str(Json.Get(obj, "color"));
        return new GridSelectOption(
            id.Length > 0 ? id : name.ToLowerInvariant().Replace(' ', '_'),
            name.Length > 0 ? name : id,
            color.Length > 0 ? color : "gray");
    }
}

public sealed record GridRelationConfig(string TargetGridId, string? BackPropertyId = null)
{
    public JsonObject ToJson()
    {
        var obj = new JsonObject { ["targetGridId"] = TargetGridId };
        if (!string.IsNullOrEmpty(BackPropertyId)) obj["backPropertyId"] = BackPropertyId;
        return obj;
    }

    public static GridRelationConfig? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var target = Json.Str(Json.Get(obj, "targetGridId"));
        if (target.Length == 0) target = Json.Str(Json.Get(obj, "targetDatabaseId"));
        if (target.Length == 0) return null;
        var back = Json.Str(Json.Get(obj, "backPropertyId"));
        return new GridRelationConfig(target, back.Length > 0 ? back : null);
    }
}

public sealed record GridRollupConfig(string RelationPropertyId, string TargetPropertyId, string Aggregation)
{
    public JsonObject ToJson() => new()
    {
        ["relationPropertyId"] = RelationPropertyId,
        ["targetPropertyId"] = TargetPropertyId,
        ["aggregation"] = Aggregation
    };

    public static GridRollupConfig? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var rel = Json.Str(Json.Get(obj, "relationPropertyId"));
        var target = Json.Str(Json.Get(obj, "targetPropertyId"));
        var agg = Json.Str(Json.Get(obj, "aggregation"));
        if (rel.Length == 0) return null;
        return new GridRollupConfig(rel, target, agg.Length > 0 ? agg : "count");
    }
}

public sealed record GridPropertyDefinition(
    string Id,
    string Name,
    GridPropertyType Type,
    List<GridSelectOption>? Options = null,
    GridRelationConfig? Relation = null,
    GridRollupConfig? Rollup = null,
    string? Formula = null,
    string? AiAutofillPrompt = null)
{
    public JsonObject ToJson()
    {
        var obj = new JsonObject
        {
            ["id"] = Id,
            ["name"] = Name,
            ["type"] = Type.ToString()
        };
        if (Options is { Count: > 0 })
        {
            var arr = new JsonArray();
            foreach (var opt in Options) arr.Add(opt.ToJson());
            obj["options"] = arr;
        }
        if (Relation is not null) obj["relation"] = Relation.ToJson();
        if (Rollup is not null) obj["rollup"] = Rollup.ToJson();
        if (!string.IsNullOrEmpty(Formula)) obj["formula"] = Formula;
        if (!string.IsNullOrEmpty(AiAutofillPrompt)) obj["aiAutofillPrompt"] = AiAutofillPrompt;
        return obj;
    }

    public static GridPropertyDefinition? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var id = Json.Str(Json.Get(obj, "id"));
        var name = Json.Str(Json.Get(obj, "name"));
        if (id.Length == 0 || name.Length == 0) return null;
        var typeStr = Json.Str(Json.Get(obj, "type"));
        if (typeStr.Length == 0 || !Enum.TryParse<GridPropertyType>(typeStr, ignoreCase: true, out var propType) ||
            !Enum.IsDefined(propType))
            propType = GridPropertyType.Text;

        List<GridSelectOption>? options = null;
        if (Json.Get(obj, "options") is JsonArray optArr)
        {
            options = new List<GridSelectOption>();
            foreach (var item in optArr)
                if (GridSelectOption.FromJson(item as JsonObject) is { } parsed)
                    options.Add(parsed);
        }

        var relation = GridRelationConfig.FromJson(Json.Get(obj, "relation") as JsonObject);
        var rollup = GridRollupConfig.FromJson(Json.Get(obj, "rollup") as JsonObject);
        var formula = Json.Str(Json.Get(obj, "formula"));
        var aiPrompt = Json.Str(Json.Get(obj, "aiAutofillPrompt"));

        return new GridPropertyDefinition(
            id,
            name,
            propType,
            options,
            relation,
            rollup,
            formula.Length > 0 ? formula : null,
            aiPrompt.Length > 0 ? aiPrompt : null);
    }
}

public sealed record GridFilterRule(string PropertyId, string Operator, string Value = "")
{
    public JsonObject ToJson() => new()
    {
        ["propertyId"] = PropertyId,
        ["operator"] = Operator,
        ["value"] = Value
    };

    public static GridFilterRule? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var propId = Json.Str(Json.Get(obj, "propertyId"));
        var op = Json.Str(Json.Get(obj, "operator"));
        if (propId.Length == 0) return null;
        return new GridFilterRule(propId, op.Length > 0 ? op : "equals", Json.Str(Json.Get(obj, "value")));
    }
}

public sealed record GridSortRule(string PropertyId, bool Descending = false)
{
    public JsonObject ToJson() => new()
    {
        ["propertyId"] = PropertyId,
        ["descending"] = Descending
    };

    public static GridSortRule? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var propId = Json.Str(Json.Get(obj, "propertyId"));
        if (propId.Length == 0) return null;
        return new GridSortRule(propId, Json.Bool(Json.Get(obj, "descending")));
    }
}

public sealed record GridViewDefinition(
    string Id,
    string Name,
    GridViewLayout Layout,
    List<GridFilterRule> Filters,
    List<GridSortRule> Sorts,
    string? GroupByPropertyId,
    List<string> VisiblePropertyIds,
    Dictionary<string, float>? ColumnWidths = null,
    string FilterConjunction = "and")
{
    public JsonObject ToJson()
    {
        var obj = new JsonObject
        {
            ["id"] = Id,
            ["name"] = Name,
            ["layout"] = Layout.ToString()
        };
        if (Filters.Count > 0)
        {
            var arr = new JsonArray();
            foreach (var f in Filters) arr.Add(f.ToJson());
            obj["filters"] = arr;
        }
        if (Sorts.Count > 0)
        {
            var arr = new JsonArray();
            foreach (var s in Sorts) arr.Add(s.ToJson());
            obj["sorts"] = arr;
        }
        if (!string.IsNullOrEmpty(GroupByPropertyId)) obj["groupByPropertyId"] = GroupByPropertyId;
        if (string.Equals(FilterConjunction, "or", StringComparison.OrdinalIgnoreCase)) obj["filterConjunction"] = "or";
        if (VisiblePropertyIds.Count > 0)
        {
            var arr = new JsonArray();
            foreach (var id in VisiblePropertyIds) arr.Add(id);
            obj["visiblePropertyIds"] = arr;
        }
        if (ColumnWidths is { Count: > 0 })
        {
            var wObj = new JsonObject();
            foreach (var kv in ColumnWidths) wObj[kv.Key] = kv.Value;
            obj["columnWidths"] = wObj;
        }
        return obj;
    }

    public static GridViewDefinition? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var id = Json.Str(Json.Get(obj, "id"));
        var name = Json.Str(Json.Get(obj, "name"));
        if (name.Length == 0) name = "View";
        if (id.Length == 0) return null;
        var layoutStr = Json.Str(Json.Get(obj, "layout"));
        if (layoutStr.Length == 0 || !Enum.TryParse<GridViewLayout>(layoutStr, ignoreCase: true, out var layout) ||
            !Enum.IsDefined(layout))
            layout = GridViewLayout.Table;

        var filters = new List<GridFilterRule>();
        if (Json.Get(obj, "filters") is JsonArray fArr)
            foreach (var item in fArr)
                if (GridFilterRule.FromJson(item as JsonObject) is { } f)
                    filters.Add(f);

        var sorts = new List<GridSortRule>();
        if (Json.Get(obj, "sorts") is JsonArray sArr)
            foreach (var item in sArr)
                if (GridSortRule.FromJson(item as JsonObject) is { } s)
                    sorts.Add(s);

        var visible = new List<string>();
        if (Json.Get(obj, "visiblePropertyIds") is JsonArray vArr)
            foreach (var item in vArr)
            {
                var v = Json.Str(item);
                if (v.Length > 0) visible.Add(v);
            }

        Dictionary<string, float>? widths = null;
        if (Json.Get(obj, "columnWidths") is JsonObject wObj)
        {
            widths = new Dictionary<string, float>(StringComparer.Ordinal);
            foreach (var kv in wObj)
                if (kv.Value is not null)
                    widths[kv.Key] = (float)Json.Double(kv.Value, 160.0);
        }

        var groupBy = Json.Str(Json.Get(obj, "groupByPropertyId"));
        var conjunction = string.Equals(Json.Str(Json.Get(obj, "filterConjunction")), "or", StringComparison.OrdinalIgnoreCase)
            ? "or" : "and";
        return new GridViewDefinition(
            id,
            name,
            layout,
            filters,
            sorts,
            groupBy.Length > 0 ? groupBy : null,
            visible,
            widths,
            conjunction);
    }
}

/// <summary>A named row-page template: block contents cloned into new rows on apply.</summary>
public sealed record GridTemplate(string Id, string Name, List<Block> Blocks)
{
    public JsonObject ToJson()
    {
        var arr = new JsonArray();
        foreach (var block in Blocks) arr.Add(block.ToJson());
        return new JsonObject
        {
            ["id"] = Id,
            ["name"] = Name,
            ["blocks"] = arr
        };
    }

    public static GridTemplate? FromJson(JsonObject? obj)
    {
        if (obj is null) return null;
        var id = Json.Str(Json.Get(obj, "id"));
        var name = Json.Str(Json.Get(obj, "name"));
        if (id.Length == 0) return null;
        var blocks = new List<Block>();
        if (Json.Get(obj, "blocks") is JsonArray arr)
        {
            foreach (var item in arr)
            {
                if (Block.FromJson(item as JsonObject) is { } block)
                    blocks.Add(block);
            }
        }
        return new GridTemplate(id, name.Length > 0 ? name : "Template", blocks);
    }
}

public sealed class GridSchema
{
    public string Id { get; set; } = string.Empty;
    public string Title { get; set; } = "New grid";
    public string? Icon { get; set; }
    public List<GridPropertyDefinition> Properties { get; } = new();
    public List<GridViewDefinition> Views { get; } = new();
    public List<GridTemplate> Templates { get; } = new();

    public GridPropertyDefinition? FindProperty(string idOrName)
        => Properties.FirstOrDefault(p =>
            string.Equals(p.Id, idOrName, StringComparison.Ordinal) ||
            string.Equals(p.Name, idOrName, StringComparison.OrdinalIgnoreCase));

    public GridViewDefinition? FindView(string? viewId)
        => string.IsNullOrEmpty(viewId)
            ? Views.FirstOrDefault()
            : Views.FirstOrDefault(v => string.Equals(v.Id, viewId, StringComparison.Ordinal)) ?? Views.FirstOrDefault();

    public JsonObject ToJson()
    {
        var props = new JsonArray();
        foreach (var p in Properties) props.Add(p.ToJson());
        var views = new JsonArray();
        foreach (var v in Views) views.Add(v.ToJson());

        var obj = new JsonObject
        {
            ["format"] = "templnote-grid",
            ["version"] = 1,
            ["id"] = Id,
            ["title"] = Title,
            ["properties"] = props,
            ["views"] = views
        };
        if (!string.IsNullOrEmpty(Icon)) obj["icon"] = Icon;
        if (Templates.Count > 0)
        {
            var templates = new JsonArray();
            foreach (var t in Templates) templates.Add(t.ToJson());
            obj["templates"] = templates;
        }
        return obj;
    }

    public static GridSchema? FromJson(JsonObject? json)
    {
        if (json is null) return null;
        var id = Json.Str(Json.Get(json, "id"));
        if (id.Length == 0) return null;

        var title = Json.Str(Json.Get(json, "title"));
        var schema = new GridSchema
        {
            Id = id,
            Title = title.Length > 0 ? title : "New grid",
            Icon = Json.Str(Json.Get(json, "icon")) is { Length: > 0 } icon ? icon : null
        };

        if (Json.Get(json, "properties") is JsonArray pArr)
            foreach (var item in pArr)
                if (GridPropertyDefinition.FromJson(item as JsonObject) is { } p)
                    schema.Properties.Add(p);

        if (Json.Get(json, "views") is JsonArray vArr)
            foreach (var item in vArr)
                if (GridViewDefinition.FromJson(item as JsonObject) is { } v)
                    schema.Views.Add(v);

        if (Json.Get(json, "templates") is JsonArray tArr)
            foreach (var item in tArr)
                if (GridTemplate.FromJson(item as JsonObject) is { } t)
                    schema.Templates.Add(t);

        return schema;
    }

    public static GridSchema CreateEmpty(string title, string? id = null)
    {
        var gridId = string.IsNullOrWhiteSpace(id) ? Guid.NewGuid().ToString("D") : id;
        var schema = new GridSchema
        {
            Id = gridId,
            Title = string.IsNullOrWhiteSpace(title) ? "New grid" : title.Trim()
        };
        schema.Properties.Add(new GridPropertyDefinition("title", "Name", GridPropertyType.Title));
        schema.Views.Add(new GridViewDefinition(
            "table", "Table", GridViewLayout.Table,
            [], [], null, ["title"]));
        return schema;
    }

    public static GridSchema CreateDefault(string title, string? id = null)
        => CreateEmpty(title, id);

    public static GridSchema CreateWithPreset(string title, string presetId, string? id = null)
    {
        var schema = CreateEmpty(title, id);
        GridPresets.Apply(schema, presetId);
        return schema;
    }
}

public sealed record GridPresetInfo(string Id, string Label, string Description);

public static class GridPresets
{
    public static IReadOnlyList<GridPresetInfo> All { get; } =
    [
        new("task_tracker", "Task Tracker", "Status, Priority, Due Date, Tags"),
        new("client_list", "Client List", "Status, Email, Phone, Value, Contact Date"),
        new("project_tracker", "Project Tracker", "Status, Target Date, Tags"),
        new("content_calendar", "Content Calendar", "Status, Publish Date, Channel, Tags")
    ];

    public static bool Apply(GridSchema schema, string presetId)
    {
        switch (presetId)
        {
            case "task_tracker":
                AddIfMissing(schema, new("status", "Status", GridPropertyType.Status, Options:
                [
                    new("todo", "Not started", "gray"),
                    new("in_progress", "In progress", "blue"),
                    new("done", "Done", "green")
                ]));
                AddIfMissing(schema, new("priority", "Priority", GridPropertyType.Select, Options:
                [
                    new("high", "High", "red"),
                    new("medium", "Medium", "amber"),
                    new("low", "Low", "gray")
                ]));
                AddIfMissing(schema, new("due", "Due Date", GridPropertyType.Date));
                AddIfMissing(schema, new("tags", "Tags", GridPropertyType.MultiSelect, Options:
                [
                    new("work", "Work", "purple"),
                    new("personal", "Personal", "amber"),
                    new("urgent", "Urgent", "red")
                ]));
                SetViews(schema,
                    new("table", "Table", GridViewLayout.Table, [], [], null, ["title", "status", "priority", "due", "tags"]),
                    new("board", "Board", GridViewLayout.Board, [], [], "status", ["title", "priority", "due"]),
                    new("list", "List", GridViewLayout.List, [], [], null, ["title", "status", "due"]),
                    new("calendar", "Calendar", GridViewLayout.Calendar, [], [], null, ["title", "due", "status"]));
                return true;

            case "client_list":
                AddIfMissing(schema, new("status", "Status", GridPropertyType.Status, Options:
                [
                    new("lead", "Lead", "gray"),
                    new("active", "Active", "green"),
                    new("paused", "Paused", "amber")
                ]));
                AddIfMissing(schema, new("email", "Email", GridPropertyType.Email));
                AddIfMissing(schema, new("phone", "Phone", GridPropertyType.Phone));
                AddIfMissing(schema, new("value", "Value", GridPropertyType.Number));
                AddIfMissing(schema, new("contact_date", "Last Contact", GridPropertyType.Date));
                SetViews(schema,
                    new("table", "Table", GridViewLayout.Table, [], [], null, ["title", "status", "email", "phone", "value", "contact_date"]),
                    new("board", "Board", GridViewLayout.Board, [], [], "status", ["title", "value", "contact_date"]),
                    new("gallery", "Gallery", GridViewLayout.Gallery, [], [], null, ["title", "status", "value"]));
                return true;

            case "project_tracker":
                AddIfMissing(schema, new("status", "Status", GridPropertyType.Status, Options:
                [
                    new("planning", "Planning", "gray"),
                    new("in_progress", "In progress", "blue"),
                    new("shipped", "Shipped", "green")
                ]));
                AddIfMissing(schema, new("target_date", "Target Date", GridPropertyType.Date));
                AddIfMissing(schema, new("tags", "Tags", GridPropertyType.MultiSelect, Options:
                [
                    new("core", "Core", "purple"),
                    new("design", "Design", "blue")
                ]));
                SetViews(schema,
                    new("table", "Table", GridViewLayout.Table, [], [], null, ["title", "status", "target_date", "tags"]),
                    new("board", "Board", GridViewLayout.Board, [], [], "status", ["title", "target_date"]),
                    new("list", "List", GridViewLayout.List, [], [], null, ["title", "status", "target_date"]));
                return true;

            case "content_calendar":
                AddIfMissing(schema, new("status", "Status", GridPropertyType.Status, Options:
                [
                    new("idea", "Idea", "gray"),
                    new("drafting", "Drafting", "blue"),
                    new("published", "Published", "green")
                ]));
                AddIfMissing(schema, new("publish_date", "Publish Date", GridPropertyType.Date));
                AddIfMissing(schema, new("channel", "Channel", GridPropertyType.Select, Options:
                [
                    new("blog", "Blog", "purple"),
                    new("youtube", "YouTube", "red"),
                    new("social", "Social", "blue")
                ]));
                AddIfMissing(schema, new("tags", "Tags", GridPropertyType.MultiSelect));
                SetViews(schema,
                    new("table", "Table", GridViewLayout.Table, [], [], null, ["title", "status", "publish_date", "channel", "tags"]),
                    new("board", "Board", GridViewLayout.Board, [], [], "status", ["title", "publish_date", "channel"]),
                    new("calendar", "Calendar", GridViewLayout.Calendar, [], [], null, ["title", "publish_date", "status"]),
                    new("gallery", "Gallery", GridViewLayout.Gallery, [], [], null, ["title", "status", "channel"]));
                return true;

            default:
                return false;
        }
    }

    private static void AddIfMissing(GridSchema schema, GridPropertyDefinition prop)
    {
        if (schema.FindProperty(prop.Id) is null)
            schema.Properties.Add(prop);
    }

    private static void SetViews(GridSchema schema, params GridViewDefinition[] views)
    {
        schema.Views.Clear();
        schema.Views.AddRange(views);
    }
}
