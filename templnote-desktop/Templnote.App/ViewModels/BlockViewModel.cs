using System.Collections.ObjectModel;
using System.Text.Json.Nodes;
using Templnote.Core;
using Templnote.Engine;

namespace Templnote.App.ViewModels;

public sealed class BlockViewModel : BaseViewModel
{
    private string _text = string.Empty;
    private bool _checked;
    private bool _isFocused;
    private string _parentId = string.Empty;
    private string _type = "paragraph";
    private int _headingLevel;
    private string _codeLanguage = string.Empty;
    private string _calloutType = string.Empty;
    private string _imageSource = string.Empty;
    private double _imageWidthRatio = 1.0;
    private int _columnCount;
    private bool _collapsed;
    private string _align = "left";
    private readonly ObservableCollection<ColumnGroupViewModel> _columnGroups = new();

    public string Id { get; init; } = string.Empty;

    public string ParentId
    {
        get => _parentId;
        private set => SetProperty(ref _parentId, value);
    }

    public string Type
    {
        get => _type;
        private set
        {
            if (!SetProperty(ref _type, value)) return;
            NotifyShape();
        }
    }

    public int HeadingLevel
    {
        get => _headingLevel;
        private set
        {
            if (!SetProperty(ref _headingLevel, value)) return;
            NotifyShape();
        }
    }

    private void NotifyShape()
    {
        OnPropertyChanged(nameof(IsTodo));
        OnPropertyChanged(nameof(IsCode));
        OnPropertyChanged(nameof(IsQuote));
        OnPropertyChanged(nameof(IsHeading));
        OnPropertyChanged(nameof(HasMarker));
        OnPropertyChanged(nameof(HasTable));
        OnPropertyChanged(nameof(HasColumns));
        OnPropertyChanged(nameof(IsCallout));
        OnPropertyChanged(nameof(IsDivider));
        OnPropertyChanged(nameof(IsImage));
        OnPropertyChanged(nameof(IsToggle));
        OnPropertyChanged(nameof(IsMath));
        OnPropertyChanged(nameof(IsDiagram));
        OnPropertyChanged(nameof(IsChart));
        OnPropertyChanged(nameof(IsStructural));
        OnPropertyChanged(nameof(IsCollapsed));
        OnPropertyChanged(nameof(ToggleGlyph));
        OnPropertyChanged(nameof(DataLabel));
        OnPropertyChanged(nameof(HasDataLabel));
        OnPropertyChanged(nameof(HasCodeLanguage));
        OnPropertyChanged(nameof(Marker));
        OnPropertyChanged(nameof(DisplayMarker));
        OnPropertyChanged(nameof(FontSize));
        OnPropertyChanged(nameof(FirstLineHeight));
        OnPropertyChanged(nameof(IsBold));
        OnPropertyChanged(nameof(FontFamily));
        OnPropertyChanged(nameof(IsEditable));
        OnPropertyChanged(nameof(BlockLabel));
        OnPropertyChanged(nameof(IsListLike));
        OnPropertyChanged(nameof(ShowMarker));
    }

    public bool IsTodo => Type == "todo";
    public bool IsCode => Type == "code";
    public bool IsQuote => Type == "quote";
    public bool IsHeading => Type == "heading";
    public bool HasMarker => Type is "heading" or "bullet" or "numberedList" or "quote";

    /// <summary>List markers are always visible; heading/quote syntax appears
    /// only while the block is focused, like Obsidian's live preview.</summary>
    public bool ShowMarker => HasMarker && (Type is "bullet" or "numberedList" || IsFocused);
    public bool HasTable => Type == "table";
    public bool HasColumns => Type == "columns";
    public bool IsCallout => Type == "callout";
    public bool IsDivider => Type == "divider";
    public bool IsImage => Type == "image";
    public bool IsToggle => Type == "toggle";

    /// <summary>Toggle blocks collapse their nested children. The state lives
    /// in metadata so it is shared with remote editors and persisted.</summary>
    public bool IsCollapsed
    {
        get => _collapsed;
        private set
        {
            if (!SetProperty(ref _collapsed, value)) return;
            OnPropertyChanged(nameof(ToggleGlyph));
        }
    }

    public string ToggleGlyph => IsCollapsed ? "\uE76B" : "\uE70D";

    /// <summary>Small metadata label for source-carrying structural types.</summary>
    public string DataLabel => Type switch
    {
        "math" => "Math",
        "diagram" => "Mermaid diagram",
        "chart" => "Chart data",
        _ => string.Empty
    };

    public bool HasDataLabel => DataLabel.Length > 0;

    public IReadOnlyList<ColumnGroupViewModel> ColumnGroups => _columnGroups;

    private double _childOpacity = 1.0;

    /// <summary>Nested blocks under a collapsed toggle dim instead of
    /// disappearing — the flat document keeps every caret reachable.</summary>
    public double ChildOpacity
    {
        get => _childOpacity;
        private set => SetProperty(ref _childOpacity, value);
    }

    public void SetChildOpacity(double value) => ChildOpacity = Math.Clamp(value, 0.1, 1.0);

    /// <summary>Rebuild the column headers when the document changes.</summary>
    public void SetColumnGroups(IEnumerable<ColumnGroupViewModel> groups)
    {
        var incoming = groups.ToList();
        if (_columnGroups.Count == incoming.Count
            && _columnGroups.Select(g => g.Label).SequenceEqual(incoming.Select(g => g.Label))
            && _columnGroups.Select(g => g.Width).SequenceEqual(incoming.Select(g => g.Width))) return;
        _columnGroups.Clear();
        foreach (var group in incoming) _columnGroups.Add(group);
        OnPropertyChanged(nameof(ColumnGroups));
    }

    public bool IsMath => Type == "math";
    public bool IsDiagram => Type == "diagram";
    public bool IsChart => Type == "chart";
    public bool HasCodeLanguage => IsCode && CodeLanguage.Length > 0;

    /// <summary>Blocks without an editable text layer. They get a delete
    /// affordance in the gutter because Backspace in a neighbouring block
    /// cannot remove them.</summary>
    public bool IsStructural => Type is "divider" or "image" or "table" or "columns" or "column";

    /// <summary>Only text-bearing blocks get an editable TextBox. Math,
    /// diagram and chart carry their source as block text, so they are
    /// editable here even though the engine treats them as structured data.</summary>
    public bool IsEditable => BlockCatalog.IsTextEditable(BlockTypes.FromName(Type))
        || IsMath || IsDiagram || IsChart;

    public string BlockLabel => Type switch
    {
        "divider" => "Divider",
        "image" => "Image",
        "table" => "Table",
        "columns" => $"Columns · {Math.Clamp(ColumnCount, 2, 5)}",
        "column" => "Column",
        _ => string.Empty
    };

    public string Align
    {
        get => _align;
        private set
        {
            if (!SetProperty(ref _align, value)) return;
            OnPropertyChanged(nameof(TextAlignment));
            OnPropertyChanged(nameof(IsAlignLeft));
            OnPropertyChanged(nameof(IsAlignCenter));
            OnPropertyChanged(nameof(IsAlignRight));
        }
    }

    public string TextAlignment => Align;

    public bool IsAlignLeft => Align == "left";
    public bool IsAlignCenter => Align == "center";
    public bool IsAlignRight => Align == "right";

    /// <summary>Lists get a one-level offset at the top level, plus one level
    /// per actual nesting level — the same indentation model Notion uses.</summary>
    public bool IsListLike => Type is "bullet" or "numberedList" or "todo";

    /// <summary>Left offset for a block's markers and text. The grip and focus
    /// rule live outside this margin, so they stay in one vertical line.</summary>
    public double BlockIndent { get; private set; }
    public double BlockSpacing { get; private set; } = 8;

    /// <summary>Measured from the rendered text at runtime, so gutter items are
    /// centred on the real first-line box instead of an approximation.</summary>
    private double _firstLineHeight = 29;

    public double FirstLineHeight
    {
        get => _firstLineHeight;
        private set => SetProperty(ref _firstLineHeight, value);
    }

    public void SetFirstLineHeight(double height)
    {
        if (height > 0) FirstLineHeight = Math.Max(20, height);
    }

    public void SetIndent(int level, double gap)
    {
        var left = (level + (IsListLike ? 1 : 0)) * 24.0;
        if (Math.Abs(BlockIndent - left) > 0.01)
        {
            BlockIndent = left;
            OnPropertyChanged(nameof(BlockIndent));
        }
        if (Math.Abs(BlockSpacing - gap) > 0.01)
        {
            BlockSpacing = gap;
            OnPropertyChanged(nameof(BlockSpacing));
        }
    }

    public string Marker => Type switch
    {
        "heading" => new string('#', Math.Clamp(HeadingLevel, 1, 6)),
        "bullet" => "•",
        "numberedList" => "1.",
        "quote" => "❝",
        _ => string.Empty
    };
    public double FontSize => Type == "heading"
        ? Math.Max(16, 26 - (HeadingLevel - 1) * 2)
        : Type == "code" ? 14 : 15;
    public bool IsBold => Type == "heading";
    public string FontFamily => Type is "code" or "diagram" or "chart"
        ? Preferences.Instance.ResolveCodeFont()
        : IsMath
            ? Preferences.Instance.ResolveFontFamily("Serif")
            : Preferences.Instance.ResolveFontFamily(Preferences.Instance.FontFamily);

    public void NotifyFontChanged() => OnPropertyChanged(nameof(FontFamily));

    public bool IsFocused
    {
        get => _isFocused;
        set
        {
            if (!SetProperty(ref _isFocused, value)) return;
            OnPropertyChanged(nameof(DebugBorderBrush));
            OnPropertyChanged(nameof(FocusAccentVisible));
            OnPropertyChanged(nameof(ShowMarker));
        }
    }

    /// <summary>Keyboard focus cue drawn in the gutter. This is a foreground
    /// accent, not a background fill — the editor surface stays transparent.</summary>
    public bool FocusAccentVisible => IsFocused;

    private double _blockHeight;

    public bool DebugBorderVisible => Preferences.Instance.ShowBlockDebugBorders;

    /// <summary>Red for an idle block, blue for the focused one — debug only.</summary>
    public uint DebugBorderBrush => IsFocused ? 0x1E90FFu : 0xFF0000u;

    public string HeightLabel => $"{_blockHeight:0} px";

    public double BlockHeight
    {
        get => _blockHeight;
        set
        {
            if (!SetProperty(ref _blockHeight, value)) return;
            OnPropertyChanged(nameof(HeightLabel));
        }
    }

    public void NotifyDebugBorderChanged()
    {
        OnPropertyChanged(nameof(DebugBorderVisible));
        OnPropertyChanged(nameof(DebugBorderBrush));
    }

    private readonly List<int> _revealedSpans = new();
    private InlineTextModel? _inline;
    private bool _inlineDirty = true;

    public InlineTextModel Inline
    {
        get
        {
            EnsureInlineParsed();
            return _inline!;
        }
    }

    public string DisplayText
    {
        get
        {
            EnsureInlineParsed();
            return _inline!.Display;
        }
    }

    public string Text
    {
        get => _text;
        set
        {
            if (!SetProperty(ref _text, value)) return;
            _inlineDirty = true;
            OnPropertyChanged(nameof(DisplayText));
            OnPropertyChanged(nameof(Inline));
        }
    }

    private void EnsureInlineParsed()
    {
        if (_inlineDirty || _inline is null)
        {
            _inline = InlineTextModel.Parse(_text, _revealedSpans);
            _inlineDirty = false;
        }
    }

    /// <summary>Only the formatted span under the caret reveals its syntax.</summary>
    public int RevealedSpanIndex { get; private set; } = -1;

    public void SetRevealedSpan(int index)
    {
        RevealedSpanIndex = index;
        if (_revealedSpans.Count == 0 && index < 0) return;
        if (_revealedSpans.Count == 1 && _revealedSpans[0] == index) return;
        _revealedSpans.Clear();
        if (index >= 0) _revealedSpans.Add(index);
        _inlineDirty = true;
        OnPropertyChanged(nameof(DisplayText));
        OnPropertyChanged(nameof(Inline));
    }

    public void SetRevealedSpans(IReadOnlyList<int> indices)
    {
        if (indices.Count == 0) { SetRevealedSpan(-1); return; }
        if (indices.Count == 1) { SetRevealedSpan(indices[0]); return; }
        if (_revealedSpans.SequenceEqual(indices)) return;
        _revealedSpans.Clear();
        _revealedSpans.AddRange(indices);
        RevealedSpanIndex = indices[0];
        _inlineDirty = true;
        OnPropertyChanged(nameof(DisplayText));
        OnPropertyChanged(nameof(Inline));
    }

    public bool Checked
    {
        get => _checked;
        set
        {
            if (!SetProperty(ref _checked, value)) return;
            OnPropertyChanged(nameof(TodoGlyph));
        }
    }

    public string TodoGlyph => Checked ? "\uE73E" : "\uE739";

    public string CodeLanguage
    {
        get => _codeLanguage;
        private set
        {
            if (!SetProperty(ref _codeLanguage, value)) return;
            OnPropertyChanged(nameof(HasCodeLanguage));
        }
    }

    public string CalloutType
    {
        get => _calloutType;
        private set => SetProperty(ref _calloutType, value);
    }

    public string ImageSource
    {
        get => _imageSource;
        internal set => SetProperty(ref _imageSource, value);
    }

    public double ImageWidthRatio
    {
        get => _imageWidthRatio;
        internal set
        {
            if (!SetProperty(ref _imageWidthRatio, value)) return;
            OnPropertyChanged(nameof(ImageMaxWidth));
        }
    }

    public double ImageMaxWidth => 640 * Math.Clamp(ImageWidthRatio, 0.2, 1.0);

    public string NumberMarker { get; private set; } = "1.";
    public string DisplayMarker => Type == "numberedList" ? NumberMarker : Marker;

    public void SetNumber(int number)
    {
        var marker = number + ".";
        if (NumberMarker == marker) return;
        NumberMarker = marker;
        OnPropertyChanged(nameof(NumberMarker));
        OnPropertyChanged(nameof(DisplayMarker));
    }

    public int ColumnCount
    {
        get => _columnCount;
        private set
        {
            if (!SetProperty(ref _columnCount, value)) return;
            OnPropertyChanged(nameof(BlockLabel));
        }
    }

    public List<string> TableColumns { get; } = new();
    public List<TableRowViewModel> TableRows { get; } = new();
    private string _tableSignature = string.Empty;

    private static IEnumerable<ColumnGroupViewModel> BuildColumnGroups(int count)
    {
        var normalized = Math.Clamp(count == 0 ? 2 : count, 2, 5);
        for (var i = 0; i < normalized; ++i)
            yield return new ColumnGroupViewModel { Label = $"Column {i + 1}", Width = 160 };
    }

    /// <summary>Update the view model in place so existing visuals are kept.</summary>
    public void Sync(JsonObject json)
    {
        var metadata = Json.Get(json, "metadata") as JsonObject;
        ParentId = Json.Str(Json.Get(json, "parentId"));
        Type = Json.Str(Json.Get(json, "type"));
        HeadingLevel = Json.Int(Json.Get(json, "headingLevel"));
        Text = Json.Str(Json.Get(json, "text"));
        Checked = Json.Bool(Json.Get(metadata, "checked"));
        CodeLanguage = Json.Str(Json.Get(metadata, "codeLanguage"));
        CalloutType = Json.Str(Json.Get(metadata, "calloutType"));
        ImageSource = Json.Str(Json.Get(metadata, "imageSource"));
        ImageWidthRatio = Json.Double(Json.Get(metadata, "imageWidthRatio"), 1.0);
        ColumnCount = Json.Int(Json.Get(metadata, "columns"));
        IsCollapsed = Json.Bool(Json.Get(metadata, "collapsed"));
        if (HasColumns) SetColumnGroups(BuildColumnGroups(ColumnCount));
        Align = Json.Str(Json.Get(metadata, "align")) switch
        {
            "center" => "center",
            "right" => "right",
            _ => "left"
        };

        SyncTable(Json.Get(metadata, "table") as JsonObject);
    }

    public void Sync(Block block)
    {
        ParentId = block.ParentId;
        Type = BlockTypes.Name(block.Type);
        HeadingLevel = block.HeadingLevel;
        Text = block.Text;

        var meta = block.Metadata;
        Checked = MetaBool(meta, "checked");
        CodeLanguage = MetaStr(meta, "codeLanguage");
        CalloutType = MetaStr(meta, "calloutType");
        ImageSource = MetaStr(meta, "imageSource");
        ImageWidthRatio = MetaDouble(meta, "imageWidthRatio", 1.0);
        ColumnCount = MetaInt(meta, "columns");
        IsCollapsed = MetaBool(meta, "collapsed");
        if (HasColumns) SetColumnGroups(BuildColumnGroups(ColumnCount));
        Align = MetaStr(meta, "align") switch
        {
            "center" => "center",
            "right" => "right",
            _ => "left"
        };

        var tableObj = meta.TryGetValue("table", out var tableVal) && tableVal is not null
            ? Json.FromVariant(tableVal) as JsonObject
            : null;
        SyncTable(tableObj);
    }

    private void SyncTable(JsonObject? table)
    {
        var signature = table is not null ? Json.Serialize(table) : string.Empty;
        if (signature == _tableSignature) return;
        _tableSignature = signature;
        TableColumns.Clear();
        TableRows.Clear();
        if (table is not null)
        {
            if (Json.Get(table, "columns") is JsonArray columns)
                foreach (var column in columns)
                    if (column is JsonObject c) TableColumns.Add(Json.Str(Json.Get(c, "id")));
            if (Json.Get(table, "rows") is JsonArray rows)
                foreach (var row in rows)
                {
                    if (row is not JsonObject r) continue;
                    var rowModel = new TableRowViewModel { Id = Json.Str(Json.Get(r, "id")) };
                    if (Json.Get(r, "cells") is JsonObject cells)
                        foreach (var columnId in TableColumns)
                            rowModel.Cells.Add(new TableCellViewModel
                            {
                                RowId = rowModel.Id,
                                ColumnId = columnId,
                                ColumnIndex = TableColumns.IndexOf(columnId),
                                Text = Json.Str(Json.Get(cells, columnId))
                            });
                    TableRows.Add(rowModel);
                }
        }
        OnPropertyChanged(nameof(TableColumns));
        OnPropertyChanged(nameof(TableRows));
    }

    private static string MetaStr(Dictionary<string, object?> meta, string key)
        => meta.TryGetValue(key, out var v) && v is string s ? s : string.Empty;

    private static bool MetaBool(Dictionary<string, object?> meta, string key)
        => meta.TryGetValue(key, out var v) && v is bool b && b;

    private static int MetaInt(Dictionary<string, object?> meta, string key)
        => meta.TryGetValue(key, out var v) ? v switch
        {
            int i => i,
            long l => (int)l,
            double d => (int)d,
            _ => 0
        } : 0;

    private static double MetaDouble(Dictionary<string, object?> meta, string key, double fallback)
        => meta.TryGetValue(key, out var v) ? v switch
        {
            double d => d,
            float f => f,
            int i => i,
            long l => l,
            _ => fallback
        } : fallback;
}
