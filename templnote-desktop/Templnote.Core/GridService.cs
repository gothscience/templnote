using System.Collections.Concurrent;
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Nodes;
using Templnote.Engine;
using Templnote.Store;

namespace Templnote.Core;

public sealed record GridRowView(
    string DocPath,
    string RelativePath,
    string RowId,
    string Title,
    Dictionary<string, string> Values,
    long CreatedAt,
    long UpdatedAt);

public sealed record GridGroupView(
    string Key,
    string Label,
    string Color,
    List<GridRowView> Rows);

public sealed record GridQueryResult(
    GridSchema Schema,
    string FolderPath,
    GridViewDefinition ActiveView,
    List<GridRowView> Rows,
    List<GridGroupView> Groups);

/// <summary>
/// Manages folder-based relational grids (_grid.json + .templnote row pages),
/// SQLite indexing, filtering/sorting/grouping, two-way relations, and rollups.
/// </summary>
public sealed class GridService
{
    public const string ManifestFileName = "_grid.json";
    public const string LegacyManifestFileName = "_database.json";
    public const string GridPageFileName = "Grid.templnote";
    public const string LegacyPageFileName = "Database.templnote";

    private readonly string _documentsRoot;
    private readonly SearchDatabase _db;
    private readonly object _writeGate = new();
    private readonly ConcurrentDictionary<string, long> _manifestCheckedAt = new(StringComparer.OrdinalIgnoreCase);

    public GridService(string documentsRoot, SearchDatabase db)
    {
        _documentsRoot = Path.GetFullPath(documentsRoot);
        _db = db;
    }

    public static bool HasGridManifest(string folderPath)
        => File.Exists(Path.Combine(folderPath, ManifestFileName))
        || File.Exists(Path.Combine(folderPath, LegacyManifestFileName));

    public static string? ResolveGridPagePath(string folderPath)
    {
        var gridPage = Path.Combine(folderPath, GridPageFileName);
        if (File.Exists(gridPage)) return gridPage;
        var legacy = Path.Combine(folderPath, LegacyPageFileName);
        return File.Exists(legacy) ? legacy : null;
    }

    public static bool IsGridFullPagePath(string? path)
    {
        if (string.IsNullOrEmpty(path)) return false;
        var name = Path.GetFileName(path);
        return (string.Equals(name, GridPageFileName, StringComparison.OrdinalIgnoreCase)
            || string.Equals(name, LegacyPageFileName, StringComparison.OrdinalIgnoreCase))
            && HasGridManifest(Path.GetDirectoryName(path) ?? string.Empty);
    }

    public List<IndexedGridRecord> ListGrids() => _db.LoadAllGrids();

    public IndexedGridRecord? GetGrid(string idOrFolder)
    {
        var rec = _db.GetGrid(idOrFolder);
        if (rec is not null)
        {
            var folder = rec.FolderPath;
            if (ShouldCheckManifest(folder))
            {
                var manifest = ResolveManifestPath(folder);
                if (manifest is not null)
                {
                    var mtime = File.GetLastWriteTimeUtc(manifest).Ticks;
                    if (mtime > rec.UpdatedAt)
                    {
                        var loaded = LoadSchemaFromFile(manifest);
                        if (loaded is not null)
                        {
                            _db.UpsertGrid(loaded, folder, mtime);
                            return new IndexedGridRecord(loaded, folder, mtime);
                        }
                    }
                }
            }
            return rec;
        }

        if (Directory.Exists(idOrFolder))
        {
            var manifest = ResolveManifestPath(idOrFolder);
            if (manifest is not null)
            {
                var loaded = LoadSchemaFromFile(manifest);
                if (loaded is not null)
                {
                    var mtime = File.GetLastWriteTimeUtc(manifest).Ticks;
                    var fullFolder = Path.GetFullPath(idOrFolder);
                    _db.UpsertGrid(loaded, fullFolder, mtime);
                    return new IndexedGridRecord(loaded, fullFolder, mtime);
                }
            }
        }
        return null;
    }

    /// <summary>Reloads a manifest that changed on disk (used by the vault watcher).</summary>
    public IndexedGridRecord? ReloadSchema(string folderPath)
    {
        if (!Directory.Exists(folderPath)) return null;
        var manifest = ResolveManifestPath(folderPath);
        if (manifest is null) return null;
        var loaded = LoadSchemaFromFile(manifest);
        if (loaded is null) return null;
        var fullFolder = Path.GetFullPath(folderPath);
        var mtime = File.GetLastWriteTimeUtc(manifest).Ticks;
        _db.UpsertGrid(loaded, fullFolder, mtime);
        _manifestCheckedAt[fullFolder] = Environment.TickCount64;
        return new IndexedGridRecord(loaded, fullFolder, mtime);
    }

    private static string? ResolveManifestPath(string folderPath)
    {
        var modern = Path.Combine(folderPath, ManifestFileName);
        if (File.Exists(modern)) return modern;
        var legacy = Path.Combine(folderPath, LegacyManifestFileName);
        return File.Exists(legacy) ? legacy : null;
    }

    private bool ShouldCheckManifest(string folderPath)
    {
        var now = Environment.TickCount64;
        if (_manifestCheckedAt.TryGetValue(folderPath, out var last) && now - last < 500)
            return false;
        _manifestCheckedAt[folderPath] = now;
        return true;
    }

    public GridSchema CreateGrid(string folderPath, string title, string? presetId = null)
    {
        var fullFolder = Path.GetFullPath(folderPath);
        Directory.CreateDirectory(fullFolder);
        var manifestPath = Path.Combine(fullFolder, ManifestFileName);
        if (File.Exists(manifestPath) && LoadSchemaFromFile(manifestPath) is { } existing)
        {
            _db.UpsertGrid(existing, fullFolder, File.GetLastWriteTimeUtc(manifestPath).Ticks);
            return existing;
        }

        var schema = string.IsNullOrWhiteSpace(presetId)
            ? GridSchema.CreateEmpty(title)
            : GridSchema.CreateWithPreset(title, presetId);
        SaveSchema(fullFolder, schema);
        return schema;
    }

    public bool RenameGrid(string gridIdOrFolder, string newTitle)
        => RenameGridFolder(gridIdOrFolder, newTitle, out _, out _);

    public bool RenameGridFolder(string gridIdOrFolder, string newTitle, out string oldFolder, out string newFolder)
    {
        oldFolder = string.Empty;
        newFolder = string.Empty;
        if (string.IsNullOrWhiteSpace(newTitle)) return false;
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;

        oldFolder = rec.FolderPath;
        newFolder = rec.FolderPath;
        var trimmed = newTitle.Trim();
        var sanitizedFolder = AppPaths.SanitizeFileName(trimmed);
        var currentFolderName = Path.GetFileName(oldFolder);

        if (!string.Equals(currentFolderName, sanitizedFolder, StringComparison.OrdinalIgnoreCase) &&
            !string.IsNullOrEmpty(sanitizedFolder) &&
            Directory.Exists(oldFolder))
        {
            var parent = Path.GetDirectoryName(oldFolder) ?? _documentsRoot;
            var candidate = AppPaths.UniqueDirectoryPath(parent, sanitizedFolder);
            Directory.Move(oldFolder, candidate);
            newFolder = candidate;
            _db.UpdateGridFolderPath(rec.Schema.Id, oldFolder, newFolder);
        }

        if (!string.Equals(rec.Schema.Title, trimmed, StringComparison.Ordinal) ||
            !string.Equals(oldFolder, newFolder, StringComparison.OrdinalIgnoreCase))
        {
            rec.Schema.Title = trimmed;
            SaveSchema(newFolder, rec.Schema);
        }
        return true;
    }

    public string? AddView(string gridIdOrFolder, GridViewLayout layout)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return null;
        var baseId = layout.ToString().ToLowerInvariant();
        var viewId = baseId;
        int n = 2;
        while (rec.Schema.Views.Any(v => string.Equals(v.Id, viewId, StringComparison.Ordinal)))
            viewId = $"{baseId}_{n++}";

        var name = n > 2 ? $"{layout} {n - 1}" : layout.ToString();
        string? groupBy = null;
        if (layout == GridViewLayout.Board)
            groupBy = rec.Schema.Properties.FirstOrDefault(p => p.Type is GridPropertyType.Status or GridPropertyType.Select)?.Id;

        var visible = rec.Schema.Properties.Select(p => p.Id).ToList();
        rec.Schema.Views.Add(new GridViewDefinition(viewId, name, layout, [], [], groupBy, visible));
        SaveSchema(rec.FolderPath, rec.Schema);
        return viewId;
    }

    public bool ToggleViewSort(string gridIdOrFolder, string viewId, string propId)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Views.FindIndex(v => string.Equals(v.Id, viewId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var view = rec.Schema.Views[idx];
        var existing = view.Sorts.FirstOrDefault(s => string.Equals(s.PropertyId, propId, StringComparison.Ordinal));
        var nextSorts = new List<GridSortRule>();
        if (existing is null)
            nextSorts.Add(new GridSortRule(propId, Descending: false));
        else if (!existing.Descending)
            nextSorts.Add(new GridSortRule(propId, Descending: true));

        rec.Schema.Views[idx] = view with { Sorts = nextSorts };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool SetViewFilter(string gridIdOrFolder, string viewId, GridFilterRule? rule)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Views.FindIndex(v => string.Equals(v.Id, viewId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var view = rec.Schema.Views[idx];
        var nextFilters = rule is null ? new List<GridFilterRule>() : new List<GridFilterRule> { rule };
        rec.Schema.Views[idx] = view with { Filters = nextFilters };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    /// <summary>Replaces a view's filter set and conjunction ("and"/"or").</summary>
    public bool SetViewFilters(
        string gridIdOrFolder, string viewId,
        IReadOnlyList<GridFilterRule>? filters, string conjunction = "and")
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Views.FindIndex(v => string.Equals(v.Id, viewId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var view = rec.Schema.Views[idx];
        rec.Schema.Views[idx] = view with
        {
            Filters = filters?.ToList() ?? new List<GridFilterRule>(),
            FilterConjunction = string.Equals(conjunction, "or", StringComparison.OrdinalIgnoreCase) ? "or" : "and"
        };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool SetViewGroupBy(string gridIdOrFolder, string viewId, string? groupByPropertyId)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Views.FindIndex(v => string.Equals(v.Id, viewId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var view = rec.Schema.Views[idx];
        rec.Schema.Views[idx] = view with
        {
            GroupByPropertyId = string.IsNullOrWhiteSpace(groupByPropertyId) ? null : groupByPropertyId
        };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool SetViewSorts(string gridIdOrFolder, string viewId, IReadOnlyList<GridSortRule>? sorts)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Views.FindIndex(v => string.Equals(v.Id, viewId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var view = rec.Schema.Views[idx];
        rec.Schema.Views[idx] = view with { Sorts = sorts?.ToList() ?? new List<GridSortRule>() };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool DeleteRow(string docPath)
    {
        var fullPath = Path.GetFullPath(docPath);
        lock (_writeGate)
        {
            var doc = File.Exists(fullPath) ? LoadDocument(fullPath) : null;
            var rowId = doc?.RowId ?? _db.GetRowIdByPath(fullPath);
            var targetRef = string.IsNullOrWhiteSpace(rowId) ? null : GridRefs.ForRow(rowId);

            // Collect references before the row disappears from the index.
            var referencing = _db.LoadRowsReferencingTarget(fullPath);

            // The deleted row may have been the source of two-way relations.
            if (doc is not null && !string.IsNullOrWhiteSpace(doc.GridId))
            {
                var sourceGrid = GetGrid(doc.GridId!);
                if (sourceGrid is not null && targetRef is not null)
                {
                    foreach (var prop in sourceGrid.Schema.Properties.Where(p =>
                                 p.Type == GridPropertyType.Relation && p.Relation?.BackPropertyId is not null))
                    {
                        if (!doc.PageProperties.TryGetValue(prop.Id, out var raw)) continue;
                        var targetGrid = GetGrid(prop.Relation!.TargetGridId);
                        if (targetGrid is null) continue;
                        foreach (var value in ParseStringArray(raw))
                        {
                            var targetPath = ResolveRelationPath(value, rowId, fullPath);
                            if (targetPath is null || !File.Exists(targetPath)) continue;
                            MutateBackRelation(targetPath, prop.Relation.BackPropertyId!, targetRef, add: false, targetGrid.Schema);
                        }
                    }
                }
            }

            foreach (var (sourcePath, _) in referencing)
            {
                if (string.Equals(sourcePath, fullPath, StringComparison.OrdinalIgnoreCase)) continue;
                RemoveReferences(sourcePath, [fullPath], targetRef is null ? [] : [targetRef]);
            }

            if (File.Exists(fullPath))
                File.Delete(fullPath);
            _db.DeleteGridRow(fullPath);
            return true;
        }
    }

    public void DeleteGridByFolder(string folderPath)
    {
        var fullFolder = Path.GetFullPath(folderPath);
        lock (_writeGate)
        {
            var rec = GetGrid(fullFolder);
            if (rec is not null)
            {
                var rows = _db.LoadGridRows(rec.Schema.Id);
                var rowPaths = rows.Select(r => r.DocPath).ToHashSet(StringComparer.OrdinalIgnoreCase);
                var rowRefs = rows
                    .Where(r => !string.IsNullOrWhiteSpace(r.RowId))
                    .Select(r => GridRefs.ForRow(r.RowId))
                    .ToHashSet(StringComparer.OrdinalIgnoreCase);

                // Clean up references held by rows that live outside the deleted grid.
                foreach (var (sourcePath, _) in _db.LoadRowsReferencingTargetPrefix(fullFolder))
                {
                    if (rowPaths.Contains(sourcePath)) continue;
                    RemoveReferences(sourcePath, rowPaths, rowRefs);
                }
            }
            _db.DeleteGridByFolder(fullFolder);
        }
    }

    /// <summary>
    /// Removes relation values from a document when their target row was deleted.
    /// Matching is by stable row ref or by resolved path so legacy values are covered too.
    /// </summary>
    private void RemoveReferences(
        string sourcePath,
        IReadOnlyCollection<string> targetPaths,
        IReadOnlyCollection<string> targetRefs)
    {
        if (!File.Exists(sourcePath)) return;
        var doc = LoadDocument(sourcePath);
        if (doc is null || string.IsNullOrWhiteSpace(doc.GridId)) return;
        var rec = GetGrid(doc.GridId!);
        if (rec is null) return;

        var pathSet = new HashSet<string>(targetPaths, StringComparer.OrdinalIgnoreCase);
        var refSet = new HashSet<string>(targetRefs, StringComparer.OrdinalIgnoreCase);
        bool changed = false;

        foreach (var prop in rec.Schema.Properties.Where(p => p.Type == GridPropertyType.Relation))
        {
            if (!doc.PageProperties.TryGetValue(prop.Id, out var raw)) continue;
            var values = ParseStringArray(raw);
            var kept = values.Where(value =>
            {
                if (refSet.Contains(value.Trim())) return false;
                var resolved = ResolveRelationPath(value, doc.RowId, sourcePath);
                return resolved is null || !pathSet.Contains(resolved);
            }).ToList();

            if (kept.Count == values.Count) continue;
            doc.SetPageProperty(prop.Id, kept.Count > 0 ? SerializeStringArray(kept) : null);
            changed = true;
        }

        if (!changed) return;
        WriteDocumentAtomic(sourcePath, doc);
        IndexRowDocument(sourcePath, doc, rec.Schema);
    }

    public string RenameRowFile(string docPath, string newTitle)
    {
        var fullPath = Path.GetFullPath(docPath);
        if (!File.Exists(fullPath) || string.IsNullOrWhiteSpace(newTitle)) return fullPath;
        if (IsGridFullPagePath(fullPath))
            return fullPath;

        lock (_writeGate)
        {
            // Ensure the row has a stable identity before its path changes so that
            // relation values never need to be rewritten for a rename.
            var doc = LoadDocument(fullPath);
            if (doc is not null && string.IsNullOrWhiteSpace(doc.RowId))
            {
                doc.SetRowId(Guid.NewGuid().ToString("N"));
                WriteDocumentAtomic(fullPath, doc);
            }

            var folder = Path.GetDirectoryName(fullPath) ?? _documentsRoot;
            var slug = Slugify(newTitle.Trim());
            var currentStem = Path.GetFileNameWithoutExtension(fullPath);
            if (string.Equals(currentStem, slug, StringComparison.OrdinalIgnoreCase))
                return fullPath;

            var target = MakeUniqueFilePath(folder, slug);
            File.Move(fullPath, target);
            _db.RenameGridRowPath(fullPath, target);
            if (doc is not null && !string.IsNullOrWhiteSpace(doc.GridId))
            {
                var rec = GetGrid(doc.GridId!);
                if (rec is not null)
                    IndexRowDocument(target, doc, rec.Schema);
            }
            return target;
        }
    }

    public bool ApplyPreset(string gridIdOrFolder, string presetId)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        if (!GridPresets.Apply(rec.Schema, presetId)) return false;
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public GridPropertyDefinition? AddProperty(
        string gridIdOrFolder,
        string name,
        GridPropertyType type,
        string? aiAutofillPrompt = null)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return null;

        var cleanName = string.IsNullOrWhiteSpace(name) ? type.ToString() : name.Trim();
        var baseId = Slugify(cleanName).Replace('-', '_');
        var id = baseId;
        int n = 2;
        while (rec.Schema.FindProperty(id) is not null)
            id = $"{baseId}_{n++}";

        List<GridSelectOption>? opts = type switch
        {
            GridPropertyType.Status =>
            [
                new("todo", "Not started", "gray"),
                new("in_progress", "In progress", "blue"),
                new("done", "Done", "green")
            ],
            GridPropertyType.Select or GridPropertyType.MultiSelect =>
            [
                new("option_1", "Option 1", "gray")
            ],
            _ => null
        };

        var prop = new GridPropertyDefinition(id, cleanName, type, opts, AiAutofillPrompt: aiAutofillPrompt);
        rec.Schema.Properties.Add(prop);
        foreach (var v in rec.Schema.Views)
        {
            if (!v.VisiblePropertyIds.Contains(id, StringComparer.Ordinal))
                v.VisiblePropertyIds.Add(id);
        }
        SaveSchema(rec.FolderPath, rec.Schema);
        return prop;
    }

    public bool UpdateProperty(
        string gridIdOrFolder,
        string propId,
        string? newName = null,
        GridPropertyType? newType = null,
        List<GridSelectOption>? newOptions = null)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Properties.FindIndex(p => string.Equals(p.Id, propId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var cur = rec.Schema.Properties[idx];
        var updatedType = newType ?? cur.Type;
        var updatedOpts = newOptions ?? cur.Options;
        if (updatedOpts is null && updatedType == GridPropertyType.Status)
        {
            updatedOpts =
            [
                new("todo", "Not started", "gray"),
                new("in_progress", "In progress", "blue"),
                new("done", "Done", "green")
            ];
        }
        rec.Schema.Properties[idx] = cur with
        {
            Name = string.IsNullOrWhiteSpace(newName) ? cur.Name : newName.Trim(),
            Type = updatedType,
            Options = updatedOpts,
            Formula = cur.Type == GridPropertyType.Formula || updatedType == GridPropertyType.Formula ? cur.Formula : null,
            AiAutofillPrompt = cur.AiAutofillPrompt
        };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool SetPropertyFormula(string gridIdOrFolder, string propId, string? formula)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Properties.FindIndex(p => string.Equals(p.Id, propId, StringComparison.Ordinal));
        if (idx < 0) return false;
        rec.Schema.Properties[idx] = rec.Schema.Properties[idx] with
        {
            Formula = string.IsNullOrWhiteSpace(formula) ? null : formula.Trim()
        };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool SetPropertyAiPrompt(string gridIdOrFolder, string propId, string? prompt)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Properties.FindIndex(p => string.Equals(p.Id, propId, StringComparison.Ordinal));
        if (idx < 0) return false;
        rec.Schema.Properties[idx] = rec.Schema.Properties[idx] with
        {
            AiAutofillPrompt = string.IsNullOrWhiteSpace(prompt) ? null : prompt.Trim()
        };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public GridPropertyDefinition? DuplicateProperty(string gridIdOrFolder, string propId)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return null;
        var cur = rec.Schema.FindProperty(propId);
        if (cur is null || cur.Type == GridPropertyType.Title) return null;

        var name = $"{cur.Name} Copy";
        var baseId = Slugify(name).Replace('-', '_');
        var id = baseId;
        int n = 2;
        while (rec.Schema.FindProperty(id) is not null)
            id = $"{baseId}_{n++}";

        var copy = cur with
        {
            Id = id,
            Name = name,
            // Copy mutable option/config objects so later edits stay independent.
            Options = cur.Options?.Select(o => o with { }).ToList(),
            Relation = cur.Relation is null ? null : cur.Relation with { },
            Rollup = cur.Rollup is null ? null : cur.Rollup with { }
        };

        rec.Schema.Properties.Add(copy);
        foreach (var v in rec.Schema.Views)
        {
            if (!v.VisiblePropertyIds.Contains(id, StringComparer.Ordinal))
                v.VisiblePropertyIds.Add(id);
        }
        SaveSchema(rec.FolderPath, rec.Schema);
        return copy;
    }

    public bool DeleteProperty(string gridIdOrFolder, string propId)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var cur = rec.Schema.FindProperty(propId);
        if (cur is null || cur.Type == GridPropertyType.Title) return false;

        rec.Schema.Properties.RemoveAll(p => string.Equals(p.Id, cur.Id, StringComparison.Ordinal));
        foreach (var v in rec.Schema.Views)
            v.VisiblePropertyIds.RemoveAll(id => string.Equals(id, cur.Id, StringComparison.Ordinal));
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public bool SetViewColumnWidth(string gridIdOrFolder, string viewId, string propId, float width)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var idx = rec.Schema.Views.FindIndex(v => string.Equals(v.Id, viewId, StringComparison.Ordinal));
        if (idx < 0) return false;

        var view = rec.Schema.Views[idx];
        var prop = rec.Schema.FindProperty(propId);
        float minW = prop is null ? 90f : MinColumnWidth(prop.Type);
        var widths = view.ColumnWidths is not null
            ? new Dictionary<string, float>(view.ColumnWidths, StringComparer.Ordinal)
            : new Dictionary<string, float>(StringComparer.Ordinal);
        widths[propId] = Math.Clamp(width, minW, 600f);
        rec.Schema.Views[idx] = view with { ColumnWidths = widths };
        SaveSchema(rec.FolderPath, rec.Schema);
        return true;
    }

    public static float MinColumnWidth(GridPropertyType type) => type switch
    {
        GridPropertyType.Checkbox => 56f,
        GridPropertyType.Number or GridPropertyType.Date
            or GridPropertyType.Select or GridPropertyType.Status => 90f,
        _ => 120f
    };

    public void SaveSchema(string folderPath, GridSchema schema)
    {
        var fullFolder = Path.GetFullPath(folderPath);
        lock (_writeGate)
        {
            Directory.CreateDirectory(fullFolder);
            var manifestPath = Path.Combine(fullFolder, ManifestFileName);
            BackupOnce(manifestPath);
            var json = schema.ToJson().ToJsonString(new JsonSerializerOptions { WriteIndented = true });
            var tmp = manifestPath + ".tmp";
            File.WriteAllText(tmp, json);
            File.Move(tmp, manifestPath, overwrite: true);
            _db.UpsertGrid(schema, fullFolder, File.GetLastWriteTimeUtc(manifestPath).Ticks);
            _manifestCheckedAt[fullFolder] = Environment.TickCount64;
        }
    }

    private static void BackupOnce(string path)
    {
        try
        {
            if (!File.Exists(path)) return;
            var backup = path + ".bak";
            // Keep the immediately previous manifest as a recovery point.
            // Rotation is best-effort and must never block a save.
            File.Copy(path, backup, overwrite: true);
        }
        catch
        {
            // Backups are best-effort and must never block a save.
        }
    }

    public string CreateRow(string gridIdOrFolder, string title, Dictionary<string, string>? initialProperties = null)
    {
        var rec = GetGrid(gridIdOrFolder)
            ?? throw new InvalidOperationException($"Grid '{gridIdOrFolder}' was not found.");

        var cleanTitle = string.IsNullOrWhiteSpace(title) ? "Untitled" : title.Trim();
        var fileName = MakeUniqueFilePath(rec.FolderPath, Slugify(cleanTitle));

        var doc = new Document();
        doc.SetGridId(rec.Schema.Id);
        doc.SetRowId(Guid.NewGuid().ToString("N"));
        var h1 = Block.Create(BlockType.Heading, cleanTitle);
        h1.HeadingLevel = 1;
        doc.AppendBlock(h1);
        doc.AppendBlock(Block.Create(BlockType.Paragraph, string.Empty));

        if (initialProperties is not null)
        {
            foreach (var kv in initialProperties)
            {
                if (kv.Value is not null)
                    doc.SetPageProperty(kv.Key, kv.Value);
            }
        }

        WriteDocumentAtomic(fileName, doc);
        IndexRowDocument(fileName, doc, rec.Schema);
        return fileName;
    }

    /// <summary>Captures a row document's blocks as a named reusable template.</summary>
    public GridTemplate? SaveTemplateFromRow(string gridIdOrFolder, string docPath, string? name = null)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return null;
        var doc = LoadDocument(Path.GetFullPath(docPath));
        if (doc is null) return null;

        var templateName = string.IsNullOrWhiteSpace(name)
            ? ExtractTitle(doc, "Template")
            : name.Trim();
        var template = new GridTemplate(
            Guid.NewGuid().ToString("D"), templateName,
            doc.Blocks.Select(b => b.Clone()).ToList());
        rec.Schema.Templates.Add(template);
        SaveSchema(rec.FolderPath, rec.Schema);
        return template;
    }

    public bool DeleteTemplate(string gridIdOrFolder, string templateId)
    {
        var rec = GetGrid(gridIdOrFolder);
        if (rec is null) return false;
        var removed = rec.Schema.Templates.RemoveAll(t => string.Equals(t.Id, templateId, StringComparison.Ordinal)) > 0;
        if (removed) SaveSchema(rec.FolderPath, rec.Schema);
        return removed;
    }

    /// <summary>Creates a row whose page content starts as a clone of the template's
    /// blocks (fresh ids, parents remapped, first heading retitled to the row title).</summary>
    public string CreateRowFromTemplate(
        string gridIdOrFolder, string templateId, string title,
        Dictionary<string, string>? initialProperties = null)
    {
        var rec = GetGrid(gridIdOrFolder)
            ?? throw new InvalidOperationException($"Grid '{gridIdOrFolder}' was not found.");
        var template = rec.Schema.Templates.FirstOrDefault(t => string.Equals(t.Id, templateId, StringComparison.Ordinal))
            ?? throw new InvalidOperationException($"Template '{templateId}' was not found.");

        var cleanTitle = string.IsNullOrWhiteSpace(title) ? "Untitled" : title.Trim();
        var fileName = MakeUniqueFilePath(rec.FolderPath, Slugify(cleanTitle));

        var doc = new Document();
        doc.SetGridId(rec.Schema.Id);
        doc.SetRowId(Guid.NewGuid().ToString("N"));

        var idMap = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var source in template.Blocks) idMap[source.Id] = Guid.NewGuid().ToString("D");

        var isFirst = true;
        foreach (var source in template.Blocks)
        {
            var copy = source.Clone();
            copy.Id = idMap[source.Id];
            copy.ParentId = source.ParentId.Length > 0 && idMap.TryGetValue(source.ParentId, out var newParent)
                ? newParent
                : string.Empty;
            if (isFirst && copy.Type == BlockType.Heading)
                copy.Text = cleanTitle;
            isFirst = false;
            doc.AppendBlock(copy);
        }
        if (template.Blocks.Count == 0)
        {
            var h1 = Block.Create(BlockType.Heading, cleanTitle);
            h1.HeadingLevel = 1;
            doc.AppendBlock(h1);
            doc.AppendBlock(Block.Create(BlockType.Paragraph, string.Empty));
        }

        if (initialProperties is not null)
        {
            foreach (var kv in initialProperties)
            {
                if (kv.Value is not null)
                    doc.SetPageProperty(kv.Key, kv.Value);
            }
        }

        WriteDocumentAtomic(fileName, doc);
        IndexRowDocument(fileName, doc, rec.Schema);
        return fileName;
    }

    public bool UpdateRowProperties(string docPath, IReadOnlyDictionary<string, string?> updates)
    {
        var fullPath = Path.GetFullPath(docPath);
        lock (_writeGate)
        {
            if (!File.Exists(fullPath)) return false;

            var doc = LoadDocument(fullPath);
            if (doc is null) return false;

            IndexedGridRecord? gridRec = !string.IsNullOrEmpty(doc.GridId)
                ? GetGrid(doc.GridId!)
                : null;

            var normalizedUpdates = new Dictionary<string, string?>(updates, StringComparer.Ordinal);
            if (gridRec is not null)
            {
                foreach (var prop in gridRec.Schema.Properties.Where(p => p.Type == GridPropertyType.Relation))
                {
                    if (!normalizedUpdates.TryGetValue(prop.Id, out var raw) || raw is null) continue;
                    var refs = NormalizeRelationList(ParseStringArray(raw));
                    normalizedUpdates[prop.Id] = SerializeStringArray(refs);
                }
            }

            var oldRelations = new Dictionary<string, List<string>>(StringComparer.Ordinal);
            if (gridRec is not null)
            {
                foreach (var prop in gridRec.Schema.Properties.Where(p => p.Type == GridPropertyType.Relation))
                {
                    if (doc.PageProperties.TryGetValue(prop.Id, out var raw))
                        oldRelations[prop.Id] = NormalizeRelationList(ParseStringArray(raw));
                }
            }

            foreach (var kv in normalizedUpdates)
            {
                if (string.Equals(kv.Key, "title", StringComparison.OrdinalIgnoreCase) && kv.Value is not null)
                {
                    if (doc.Blocks.Count > 0 && doc.Blocks[0].Type == BlockType.Heading)
                        doc.UpdateBlockText(doc.Blocks[0].Id, kv.Value);
                }
                else
                {
                    doc.SetPageProperty(kv.Key, kv.Value);
                }
            }

            WriteDocumentAtomic(fullPath, doc);
            if (gridRec is not null)
            {
                IndexRowDocument(fullPath, doc, gridRec.Schema);
                SyncBackRelations(fullPath, doc, gridRec.Schema, oldRelations, normalizedUpdates);
            }
            return true;
        }
    }

    /// <summary>
    /// Reads the raw stored values for the given property ids from a row document.
    /// Used by the UI to capture the state required for undo/redo.
    /// </summary>
    public Dictionary<string, string?> GetRowPropertyValues(string docPath, IEnumerable<string> propIds)
    {
        var result = new Dictionary<string, string?>(StringComparer.Ordinal);
        var doc = LoadDocument(Path.GetFullPath(docPath));
        if (doc is null) return result;
        foreach (var id in propIds)
        {
            result[id] = doc.PageProperties.TryGetValue(id, out var value) ? value : null;
        }
        return result;
    }

    public void SyncVaultGrids()
    {
        if (!Directory.Exists(_documentsRoot)) return;

        foreach (var manifest in Directory.EnumerateFiles(_documentsRoot, ManifestFileName, SearchOption.AllDirectories)
            .Concat(Directory.EnumerateFiles(_documentsRoot, LegacyManifestFileName, SearchOption.AllDirectories)))
        {
            var schema = LoadSchemaFromFile(manifest);
            if (schema is null) continue;
            var folder = Path.GetFullPath(Path.GetDirectoryName(manifest)!);
            _db.UpsertGrid(schema, folder, File.GetLastWriteTimeUtc(manifest).Ticks);
        }

        var grids = _db.LoadAllGrids().ToDictionary(d => d.Schema.Id, StringComparer.Ordinal);
        foreach (var file in Directory.EnumerateFiles(_documentsRoot, "*.templnote", SearchOption.AllDirectories))
        {
            var doc = LoadDocument(file);
            if (doc is null || string.IsNullOrEmpty(doc.GridId)) continue;
            if (grids.TryGetValue(doc.GridId!, out var gridRec))
                IndexRowDocument(file, doc, gridRec.Schema);
        }
    }

    /// <summary>Reindexes a row after an external file rename (for example from Explorer).</summary>
    public void HandleExternalRowRename(string oldDocPath, string newDocPath)
    {
        var oldFull = Path.GetFullPath(oldDocPath);
        var newFull = Path.GetFullPath(newDocPath);
        lock (_writeGate)
        {
            _db.RenameGridRowPath(oldFull, newFull);
            IndexRowFileIfGridRow(newFull);
        }
    }

    /// <summary>Drops a row deleted outside the app and cleans up references to it.</summary>
    public void HandleExternalRowDeleted(string docPath)
        => DeleteRow(docPath);

    public void IndexRowFileIfGridRow(string docPath)
    {
        var fullPath = Path.GetFullPath(docPath);
        if (!File.Exists(fullPath) || !fullPath.EndsWith(".templnote", StringComparison.OrdinalIgnoreCase))
            return;

        var doc = LoadDocument(fullPath);
        if (doc is null || string.IsNullOrEmpty(doc.GridId))
        {
            _db.DeleteGridRow(fullPath);
            return;
        }
        var gridRec = GetGrid(doc.GridId!);
        if (gridRec is not null)
            IndexRowDocument(fullPath, doc, gridRec.Schema);
    }

    public GridQueryResult? QueryGrid(
        string gridIdOrFolder,
        string? viewId = null,
        string? searchQuery = null,
        IReadOnlyList<GridFilterRule>? extraFilters = null,
        IReadOnlyList<GridSortRule>? extraSorts = null)
    {
        var gridRec = GetGrid(gridIdOrFolder);
        if (gridRec is null) return null;

        var schema = gridRec.Schema;
        var activeView = schema.FindView(viewId) ?? new GridViewDefinition(
            "table", "Table", GridViewLayout.Table, [], [], null,
            schema.Properties.Select(p => p.Id).ToList());

        var rawRows = _db.LoadGridRows(schema.Id);
        var rollupProps = schema.Properties.Where(p => p.Type == GridPropertyType.Rollup && p.Rollup is not null).ToList();

        Dictionary<string, Dictionary<string, string>>? relatedMap = null;
        if (rollupProps.Count > 0)
        {
            var allTargetPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var r in rawRows)
                foreach (var rp in rollupProps)
                    if (r.Properties.TryGetValue(rp.Rollup!.RelationPropertyId, out var relRaw))
                        foreach (var target in ParseStringArray(relRaw))
                            if (ResolveRelationPath(target, r.RowId, r.DocPath) is { } targetPath)
                                allTargetPaths.Add(targetPath);
            // Keep a non-null map even when nothing resolves so rollups still render
            // (for example a count of 0 after every linked row was deleted).
            relatedMap = allTargetPaths.Count > 0
                ? _db.LoadRowPropertiesMap(allTargetPaths)
                : new Dictionary<string, Dictionary<string, string>>(StringComparer.OrdinalIgnoreCase);
        }

        var rows = new List<GridRowView>(rawRows.Count);
        foreach (var raw in rawRows)
        {
            var values = new Dictionary<string, string>(raw.Properties, StringComparer.Ordinal)
            {
                ["title"] = raw.Title
            };
            foreach (var prop in schema.Properties)
            {
                if (prop.Type == GridPropertyType.CreatedTime)
                    values[prop.Id] = FormatTimestamp(raw.CreatedAt);
                else if (prop.Type == GridPropertyType.LastEditedTime)
                    values[prop.Id] = FormatTimestamp(raw.UpdatedAt);
            }

            if (relatedMap is not null)
            {
                foreach (var rp in rollupProps)
                    values[rp.Id] = ComputeRollup(values, rp.Rollup!, relatedMap, raw.RowId, raw.DocPath);
            }

            EvaluateFormulas(schema, values);

            if (!string.IsNullOrWhiteSpace(searchQuery))
            {
                var q = searchQuery.Trim();
                var matches = raw.Title.Contains(q, StringComparison.OrdinalIgnoreCase)
                    || values.Values.Any(v => v.Contains(q, StringComparison.OrdinalIgnoreCase));
                if (!matches) continue;
            }

            if (!MatchesFilters(values, activeView.Filters, schema, activeView.FilterConjunction) ||
                (extraFilters is not null && !MatchesFilters(values, extraFilters, schema)))
                continue;

            var relPath = Path.GetRelativePath(_documentsRoot, raw.DocPath).Replace('\\', '/');
            rows.Add(new GridRowView(raw.DocPath, relPath, raw.RowId, raw.Title, values, raw.CreatedAt, raw.UpdatedAt));
        }

        var sorts = extraSorts is { Count: > 0 } ? extraSorts : activeView.Sorts;
        if (sorts.Count > 0)
            rows.Sort((a, b) => CompareRows(a, b, sorts, schema));

        var groups = BuildGroups(rows, activeView, schema);
        return new GridQueryResult(schema, gridRec.FolderPath, activeView, rows, groups);
    }

    private void IndexRowDocument(string docPath, Document doc, GridSchema schema)
    {
        var fullPath = Path.GetFullPath(docPath);
        var title = ExtractTitle(doc, Path.GetFileNameWithoutExtension(fullPath));
        var created = File.GetCreationTimeUtc(fullPath).Ticks;
        var updated = File.GetLastWriteTimeUtc(fullPath).Ticks;

        bool identityChanged = false;
        if (string.IsNullOrWhiteSpace(doc.RowId))
        {
            doc.SetRowId(Guid.NewGuid().ToString("N"));
            identityChanged = true;
        }
        if (!string.Equals(doc.GridId, schema.Id, StringComparison.Ordinal))
        {
            doc.SetGridId(schema.Id);
            identityChanged = true;
        }
        if (identityChanged)
            WriteDocumentAtomic(fullPath, doc);

        NormalizeRelationValues(fullPath, doc, schema);

        var relations = new List<(string PropId, string TargetDoc)>();
        foreach (var prop in schema.Properties.Where(p => p.Type == GridPropertyType.Relation))
        {
            if (doc.PageProperties.TryGetValue(prop.Id, out var raw))
            {
                foreach (var target in ParseStringArray(raw))
                {
                    var targetPath = ResolveRelationPath(target, doc.RowId, fullPath);
                    if (targetPath is not null)
                        relations.Add((prop.Id, targetPath));
                }
            }
        }

        _db.UpsertGridRow(fullPath, schema.Id, doc.RowId ?? string.Empty, title, doc.PageProperties, created, updated, relations);
    }

    /// <summary>
    /// Rewrites legacy path-valued relations to stable row refs. Called while indexing,
    /// so the migration is incremental and survives interrupted runs.
    /// </summary>
    private bool NormalizeRelationValues(string docPath, Document doc, GridSchema schema)
    {
        bool changed = false;
        foreach (var prop in schema.Properties.Where(p => p.Type == GridPropertyType.Relation))
        {
            if (!doc.PageProperties.TryGetValue(prop.Id, out var raw)) continue;
            var values = ParseStringArray(raw);
            if (values.Count == 0) continue;
            var normalized = NormalizeRelationList(values, doc.RowId, docPath);
            if (normalized.SequenceEqual(values, StringComparer.Ordinal)) continue;
            doc.SetPageProperty(prop.Id, SerializeStringArray(normalized));
            changed = true;
        }
        if (changed)
            WriteDocumentAtomic(docPath, doc);
        return changed;
    }

    private List<string> NormalizeRelationList(
        IEnumerable<string> values,
        string? selfRowId = null,
        string? selfPath = null)
    {
        var result = new List<string>();
        foreach (var value in values)
        {
            if (string.IsNullOrWhiteSpace(value)) continue;
            if (GridRefs.IsRowRef(value))
            {
                result.Add(value.Trim());
                continue;
            }
            var targetPath = ResolveRelationPath(value, selfRowId, selfPath);
            var targetRowId = targetPath is not null ? EnsureRowIdForPath(targetPath) : null;
            result.Add(targetRowId is not null ? GridRefs.ForRow(targetRowId) : value.Trim());
        }
        return result;
    }

    private string? EnsureRowIdForPath(string targetPath)
    {
        var full = Path.GetFullPath(targetPath);
        var existing = _db.GetRowIdByPath(full);
        if (!string.IsNullOrWhiteSpace(existing)) return existing;
        if (!File.Exists(full)) return null;

        var targetDoc = LoadDocument(full);
        if (targetDoc is null) return null;
        if (string.IsNullOrWhiteSpace(targetDoc.RowId))
        {
            targetDoc.SetRowId(Guid.NewGuid().ToString("N"));
            WriteDocumentAtomic(full, targetDoc);
        }
        return targetDoc.RowId;
    }

    private string? ResolveRelationPath(string value, string? selfRowId = null, string? selfPath = null)
    {
        if (GridRefs.TryGetRowId(value, out var rowId))
        {
            if (!string.IsNullOrEmpty(selfRowId) && string.Equals(rowId, selfRowId, StringComparison.Ordinal))
                return selfPath;
            return _db.GetRowPathByRowId(rowId);
        }

        if (Path.IsPathRooted(value))
            return File.Exists(value) ? Path.GetFullPath(value) : null;

        var candidate = Path.Combine(_documentsRoot, value);
        return File.Exists(candidate) ? Path.GetFullPath(candidate) : null;
    }

    public static string SerializeStringArray(IEnumerable<string> values)
    {
        var arr = new JsonArray();
        foreach (var value in values) arr.Add(value);
        return arr.ToJsonString();
    }

    private void SyncBackRelations(
        string sourcePath,
        Document sourceDoc,
        GridSchema sourceSchema,
        Dictionary<string, List<string>> oldRelations,
        IReadOnlyDictionary<string, string?> updates)
    {
        if (string.IsNullOrWhiteSpace(sourceDoc.RowId)) return;
        var sourceRef = GridRefs.ForRow(sourceDoc.RowId);

        foreach (var prop in sourceSchema.Properties.Where(p => p.Type == GridPropertyType.Relation && p.Relation?.BackPropertyId is not null))
        {
            if (!updates.ContainsKey(prop.Id)) continue;
            var backPropId = prop.Relation!.BackPropertyId!;
            var targetGrid = GetGrid(prop.Relation.TargetGridId);
            if (targetGrid is null) continue;

            var before = NormalizeRelationList(oldRelations.GetValueOrDefault(prop.Id, []), sourceDoc.RowId, sourcePath);
            var after = sourceDoc.PageProperties.TryGetValue(prop.Id, out var rawAfter)
                ? NormalizeRelationList(ParseStringArray(rawAfter), sourceDoc.RowId, sourcePath)
                : [];

            var added = after.Except(before, StringComparer.OrdinalIgnoreCase).ToList();
            var removed = before.Except(after, StringComparer.OrdinalIgnoreCase).ToList();

            foreach (var target in added)
            {
                var targetPath = ResolveRelationPath(target, sourceDoc.RowId, sourcePath);
                if (targetPath is not null)
                    MutateBackRelation(targetPath, backPropId, sourceRef, add: true, targetGrid.Schema);
            }
            foreach (var target in removed)
            {
                var targetPath = ResolveRelationPath(target, sourceDoc.RowId, sourcePath);
                if (targetPath is not null)
                    MutateBackRelation(targetPath, backPropId, sourceRef, add: false, targetGrid.Schema);
            }
        }
    }

    private void MutateBackRelation(string targetPath, string backPropId, string sourceRef, bool add, GridSchema targetSchema)
    {
        if (!File.Exists(targetPath)) return;
        var targetDoc = LoadDocument(targetPath);
        if (targetDoc is null) return;

        var list = targetDoc.PageProperties.TryGetValue(backPropId, out var raw)
            ? NormalizeRelationList(ParseStringArray(raw), targetDoc.RowId, targetPath)
            : new List<string>();

        if (add)
        {
            if (!list.Contains(sourceRef, StringComparer.OrdinalIgnoreCase))
                list.Add(sourceRef);
        }
        else
        {
            list.RemoveAll(x => string.Equals(x, sourceRef, StringComparison.OrdinalIgnoreCase));
        }

        targetDoc.SetPageProperty(backPropId, list.Count > 0 ? SerializeStringArray(list) : null);
        WriteDocumentAtomic(targetPath, targetDoc);
        IndexRowDocument(targetPath, targetDoc, targetSchema);
    }

    private string ComputeRollup(
        Dictionary<string, string> rowValues,
        GridRollupConfig cfg,
        Dictionary<string, Dictionary<string, string>> relatedMap,
        string? selfRowId,
        string? selfPath)
    {
        if (!rowValues.TryGetValue(cfg.RelationPropertyId, out var relRaw))
            return cfg.Aggregation == "count" ? "0" : string.Empty;

        var resolved = ParseStringArray(relRaw)
            .Select(value => ResolveRelationPath(value, selfRowId, selfPath))
            .Where(path => path is not null)
            .Select(path => path!)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

        if (cfg.Aggregation == "count")
            return resolved.Count.ToString(CultureInfo.InvariantCulture);
        if (resolved.Count == 0)
            return string.Empty;

        var vals = new List<string>();
        foreach (var target in resolved)
            if (relatedMap.TryGetValue(target, out var tProps) && tProps.TryGetValue(cfg.TargetPropertyId, out var v))
                vals.Add(v);

        if (cfg.Aggregation == "percent_checked")
        {
            var checkedCount = vals.Count(v => string.Equals(v, "true", StringComparison.OrdinalIgnoreCase));
            return ((int)Math.Round(100.0 * checkedCount / resolved.Count)) + "%";
        }

        if (vals.Count == 0) return string.Empty;

        return cfg.Aggregation switch
        {
            "sum" or "avg" or "min" or "max" => ComputeNumericRollup(vals, cfg.Aggregation),
            _ => string.Join(", ", vals.Where(v => !string.IsNullOrWhiteSpace(v)))
        };
    }

    private static string FormatTimestamp(long ticks)
        => new DateTime(ticks, DateTimeKind.Utc).ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture);

    private static string ComputeNumericRollup(List<string> vals, string agg)
    {
        var nums = new List<double>();
        foreach (var v in vals)
            if (double.TryParse(v, NumberStyles.Float, CultureInfo.InvariantCulture, out var d))
                nums.Add(d);
        if (nums.Count == 0) return "0";
        double result = agg switch
        {
            "sum" => nums.Sum(),
            "avg" => nums.Average(),
            "min" => nums.Min(),
            "max" => nums.Max(),
            _ => 0
        };
        return result.ToString("0.##", CultureInfo.InvariantCulture);
    }

    /// <summary>
    /// Evaluates every formula property for a single row. Formula properties may
    /// reference other formulas; resolution is recursive with a cycle guard.
    /// </summary>
    private static void EvaluateFormulas(GridSchema schema, Dictionary<string, string> values)
    {
        var formulaProps = schema.Properties
            .Where(p => p.Type == GridPropertyType.Formula && !string.IsNullOrWhiteSpace(p.Formula))
            .ToList();
        if (formulaProps.Count == 0) return;

        var byName = new Dictionary<string, GridPropertyDefinition>(StringComparer.OrdinalIgnoreCase);
        foreach (var p in schema.Properties)
        {
            byName[p.Name] = p;
            byName[p.Id] = p;
        }

        var evaluating = new HashSet<string>(StringComparer.Ordinal);
        var computed = new HashSet<string>(StringComparer.Ordinal);
        string? Resolve(string nameOrId)
        {
            if (!byName.TryGetValue(nameOrId, out var prop))
                return values.TryGetValue(nameOrId, out var direct) ? direct : null;

            if (prop.Type == GridPropertyType.Formula && !string.IsNullOrWhiteSpace(prop.Formula))
            {
                if (computed.Contains(prop.Id)) return values.TryGetValue(prop.Id, out var cached) ? cached : string.Empty;
                if (!evaluating.Add(prop.Id)) return string.Empty;
                try
                {
                    var result = GridFormula.Evaluate(prop.Formula!, Resolve);
                    values[prop.Id] = result;
                    computed.Add(prop.Id);
                    return result;
                }
                finally
                {
                    evaluating.Remove(prop.Id);
                }
            }

            return values.TryGetValue(prop.Id, out var value) ? value : null;
        }

        foreach (var fp in formulaProps)
            values[fp.Id] = Resolve(fp.Name) ?? string.Empty;
    }

    private static bool MatchesFilters(
        Dictionary<string, string> values,
        IReadOnlyList<GridFilterRule> filters,
        GridSchema schema,
        string conjunction = "and")
    {
        var or = string.Equals(conjunction, "or", StringComparison.OrdinalIgnoreCase);
        foreach (var f in filters)
        {
            values.TryGetValue(f.PropertyId, out var val);
            val ??= string.Empty;
            var ok = MatchesFilterRule(val, f);
            if (or)
            {
                if (ok) return true;
            }
            else if (!ok) return false;
        }
        return !or || filters.Count == 0;
    }

    private static bool MatchesFilterRule(string val, GridFilterRule f)
        => f.Operator switch
        {
            "equals" => string.Equals(val, f.Value, StringComparison.OrdinalIgnoreCase),
            "not_equals" => !string.Equals(val, f.Value, StringComparison.OrdinalIgnoreCase),
            "contains" => val.Contains(f.Value, StringComparison.OrdinalIgnoreCase),
            "not_contains" => !val.Contains(f.Value, StringComparison.OrdinalIgnoreCase),
            "is_empty" => string.IsNullOrWhiteSpace(val) || val == "[]",
            "is_not_empty" => !string.IsNullOrWhiteSpace(val) && val != "[]",
            "checked" => string.Equals(val, "true", StringComparison.OrdinalIgnoreCase),
            "unchecked" => !string.Equals(val, "true", StringComparison.OrdinalIgnoreCase),
            "gt" => double.TryParse(val, NumberStyles.Float, CultureInfo.InvariantCulture, out var a1)
                 && double.TryParse(f.Value, NumberStyles.Float, CultureInfo.InvariantCulture, out var b1) && a1 > b1,
            "lt" => double.TryParse(val, NumberStyles.Float, CultureInfo.InvariantCulture, out var a2)
                 && double.TryParse(f.Value, NumberStyles.Float, CultureInfo.InvariantCulture, out var b2) && a2 < b2,
            "before" => TryParseFilterDate(val, out var vd1) && TryParseFilterDate(f.Value, out var rd1) && vd1 < rd1,
            "after" => TryParseFilterDate(val, out var vd2) && TryParseFilterDate(f.Value, out var rd2) && vd2 > rd2,
            "on_or_before" => TryParseFilterDate(val, out var vd3) && TryParseFilterDate(f.Value, out var rd3) && vd3 <= rd3,
            "on_or_after" => TryParseFilterDate(val, out var vd4) && TryParseFilterDate(f.Value, out var rd4) && vd4 >= rd4,
            _ => true
        };

    private static bool TryParseFilterDate(string text, out DateTime date)
    {
        if (DateTime.TryParse(text, CultureInfo.InvariantCulture, DateTimeStyles.AllowWhiteSpaces, out var parsed))
        {
            date = parsed.Date;
            return true;
        }
        date = default;
        return false;
    }

    private static int CompareRows(
        GridRowView a,
        GridRowView b,
        IReadOnlyList<GridSortRule> sorts,
        GridSchema schema)
    {
        foreach (var s in sorts)
        {
            a.Values.TryGetValue(s.PropertyId, out var va);
            b.Values.TryGetValue(s.PropertyId, out var vb);
            va ??= string.Empty;
            vb ??= string.Empty;

            int cmp;
            var prop = schema.FindProperty(s.PropertyId);
            if (prop?.Type is GridPropertyType.Number or GridPropertyType.Rollup
                && double.TryParse(va, NumberStyles.Float, CultureInfo.InvariantCulture, out var da)
                && double.TryParse(vb, NumberStyles.Float, CultureInfo.InvariantCulture, out var db))
            {
                cmp = da.CompareTo(db);
            }
            else
            {
                cmp = StringComparer.OrdinalIgnoreCase.Compare(va, vb);
            }

            if (cmp != 0) return s.Descending ? -cmp : cmp;
        }
        return 0;
    }

    private static List<GridGroupView> BuildGroups(
        List<GridRowView> rows,
        GridViewDefinition view,
        GridSchema schema)
    {
        var groupPropId = view.GroupByPropertyId;
        if (string.IsNullOrEmpty(groupPropId))
        {
            if (view.Layout == GridViewLayout.Board)
            {
                var statusProp = schema.Properties.FirstOrDefault(p =>
                    p.Type is GridPropertyType.Status or GridPropertyType.Select);
                groupPropId = statusProp?.Id;
            }
        }

        if (string.IsNullOrEmpty(groupPropId))
            return [new GridGroupView("all", "All", "gray", rows)];

        var prop = schema.FindProperty(groupPropId);
        var groups = new List<GridGroupView>();
        var bucketMap = new Dictionary<string, GridGroupView>(StringComparer.OrdinalIgnoreCase);

        if (prop?.Options is { Count: > 0 })
        {
            foreach (var opt in prop.Options)
            {
                var g = new GridGroupView(opt.Id, opt.Name, opt.Color, new List<GridRowView>());
                groups.Add(g);
                bucketMap[opt.Id] = g;
                bucketMap[opt.Name] = g;
            }
        }

        var uncategorized = new GridGroupView(string.Empty, "No " + (prop?.Name ?? "Group"), "gray", new List<GridRowView>());
        foreach (var row in rows)
        {
            row.Values.TryGetValue(groupPropId, out var val);
            val ??= string.Empty;
            if (val.Length > 0 && bucketMap.TryGetValue(val, out var existing))
            {
                existing.Rows.Add(row);
            }
            else if (val.Length > 0)
            {
                var dynamicGroup = new GridGroupView(val, val, "gray", [row]);
                groups.Add(dynamicGroup);
                bucketMap[val] = dynamicGroup;
            }
            else
            {
                uncategorized.Rows.Add(row);
            }
        }

        if (uncategorized.Rows.Count > 0 || groups.Count == 0)
            groups.Add(uncategorized);

        return groups;
    }

    public static List<string> ParseStringArray(string raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return [];
        var trimmed = raw.Trim();
        if (trimmed.StartsWith('[') && Json.Parse(trimmed) is JsonArray arr)
        {
            var list = new List<string>(arr.Count);
            foreach (var item in arr)
            {
                var s = Json.Str(item);
                if (s.Length > 0) list.Add(s);
            }
            return list;
        }
        return trimmed.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).ToList();
    }

    private static GridSchema? LoadSchemaFromFile(string path)
    {
        try
        {
            var obj = Json.Parse(File.ReadAllText(path)) as JsonObject;
            return GridSchema.FromJson(obj);
        }
        catch { return null; }
    }

    private static Document? LoadDocument(string path)
    {
        try
        {
            var bytes = File.ReadAllBytes(path);
            var doc = new Document();
            return doc.FromUtf8Json(bytes, out _, out _, out _) ? doc : null;
        }
        catch { return null; }
    }

    private static void WriteDocumentAtomic(string path, Document doc)
    {
        var json = doc.ToJson().ToJsonString(new JsonSerializerOptions { WriteIndented = true });
        var tmp = path + ".tmp";
        File.WriteAllText(tmp, json);
        File.Move(tmp, path, overwrite: true);
    }

    private static string ExtractTitle(Document doc, string fallback)
    {
        var h1 = doc.Blocks.FirstOrDefault(b => b.Type == BlockType.Heading && !string.IsNullOrWhiteSpace(b.Text));
        if (h1 is not null) return h1.Text.Trim();
        var first = doc.Blocks.FirstOrDefault(b => !string.IsNullOrWhiteSpace(b.Text));
        return first is not null ? first.Text.Trim() : fallback;
    }

    private static string Slugify(string title)
    {
        var chars = title.Select(c => char.IsLetterOrDigit(c) ? char.ToLowerInvariant(c) : '-').ToArray();
        var slug = new string(chars).Trim('-');
        while (slug.Contains("--", StringComparison.Ordinal))
            slug = slug.Replace("--", "-", StringComparison.Ordinal);
        return slug.Length > 0 ? slug : "untitled";
    }

    private static string MakeUniqueFilePath(string folder, string slug)
    {
        var candidate = Path.Combine(folder, slug + ".templnote");
        int n = 2;
        while (File.Exists(candidate))
            candidate = Path.Combine(folder, $"{slug}-{n++}.templnote");
        return candidate;
    }
}
