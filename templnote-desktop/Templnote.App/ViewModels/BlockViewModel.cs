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
    private string _textColor = string.Empty;
    private string _highlightColor = string.Empty;
    private string _numberMarker = "1.";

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
        OnPropertyChanged(nameof(IsCollapsed));
        OnPropertyChanged(nameof(Marker));
        OnPropertyChanged(nameof(DisplayMarker));
        OnPropertyChanged(nameof(FontSize));
        OnPropertyChanged(nameof(IsBold));
        OnPropertyChanged(nameof(FontFamily));
        OnPropertyChanged(nameof(IsEditable));
        OnPropertyChanged(nameof(IsListLike));
    }

    public bool IsTodo => Type == "todo";
    public bool IsCode => Type == "code";
    public bool IsQuote => Type == "quote";
    public bool IsHeading => Type == "heading";
    public bool HasMarker => Type is "heading" or "bullet" or "numberedList" or "quote";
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
        private set => SetProperty(ref _collapsed, value);
    }

    private double _childOpacity = 1.0;

    /// <summary>Nested blocks under a collapsed toggle dim instead of
    /// disappearing — the flat document keeps every caret reachable.</summary>
    public double ChildOpacity
    {
        get => _childOpacity;
        private set => SetProperty(ref _childOpacity, value);
    }

    public void SetChildOpacity(double value) => ChildOpacity = Math.Clamp(value, 0.1, 1.0);

    public bool IsMath => Type == "math";
    public bool IsDiagram => Type == "diagram";
    public bool IsChart => Type == "chart";

    /// <summary>Only text-bearing blocks get an editable TextBox. Math,
    /// diagram and chart carry their source as block text, so they are
    /// editable here even though the engine treats them as structured data.</summary>
    public bool IsEditable => BlockCatalog.IsTextEditable(BlockTypes.FromName(Type))
        || IsMath || IsDiagram || IsChart;

    public string Align
    {
        get => _align;
        private set => SetProperty(ref _align, value);
    }

    /// <summary>Block-level text color name (empty = default).</summary>
    public string TextColor
    {
        get => _textColor;
        private set => SetProperty(ref _textColor, value);
    }

    /// <summary>Block-level highlight/background color name (empty = none).</summary>
    public string HighlightColor
    {
        get => _highlightColor;
        private set => SetProperty(ref _highlightColor, value);
    }

    /// <summary>Lists get a one-level offset at the top level, plus one level
    /// per actual nesting level — the same indentation model Notion uses.</summary>
    public bool IsListLike => Type is "bullet" or "numberedList" or "todo";

    /// <summary>Left offset for a block's markers and text. The grip and focus
    /// rule live outside this margin, so they stay in one vertical line.</summary>
    public double BlockIndent { get; private set; }
    public double BlockSpacing { get; private set; } = 8;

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
            : Preferences.Instance.ResolveEditorFontFamily();

    public void NotifyFontChanged() => OnPropertyChanged(nameof(FontFamily));

    public bool IsFocused
    {
        get => _isFocused;
        set => SetProperty(ref _isFocused, value);
    }

    public bool DebugBorderVisible => Preferences.Instance.ShowBlockDebugBorders;

    public void NotifyDebugBorderChanged()
    {
        OnPropertyChanged(nameof(DebugBorderVisible));
    }

    private readonly List<int> _revealedSpans = new();
    private InlineTextModel? _inline;
    private bool _inlineDirty = true;
    private bool _revealedDirty;
    private IReadOnlyList<BlockSpan> _engineSpans = Array.Empty<BlockSpan>();

    /// <summary>Engine attribute spans (color/highlight/link/…) in raw coordinates.</summary>
    public IReadOnlyList<BlockSpan> EngineSpans => _engineSpans;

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
            _inline = InlineTextModel.Parse(_text, _revealedSpans, _engineSpans);
            _inlineDirty = false;
            _revealedDirty = false;
        }
        else if (_revealedDirty)
        {
            _inline = _inline.WithRevealed(_revealedSpans);
            _revealedDirty = false;
        }
    }

    public void SetRevealedSpan(int index)
    {
        if (_revealedSpans.Count == 0 && index < 0) return;
        if (_revealedSpans.Count == 1 && _revealedSpans[0] == index) return;
        _revealedSpans.Clear();
        if (index >= 0) _revealedSpans.Add(index);
        _revealedDirty = true;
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
        _revealedDirty = true;
        OnPropertyChanged(nameof(DisplayText));
        OnPropertyChanged(nameof(Inline));
    }

    public bool Checked
    {
        get => _checked;
        set => SetProperty(ref _checked, value);
    }

    public string CodeLanguage
    {
        get => _codeLanguage;
        private set => SetProperty(ref _codeLanguage, value);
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
        internal set => SetProperty(ref _imageWidthRatio, value);
    }

    public string MediaUrl { get; private set; } = string.Empty;
    public string MediaTitle { get; private set; } = string.Empty;
    public string MediaDescription { get; private set; } = string.Empty;
    public string MediaThumbnail { get; private set; } = string.Empty;
    public long MediaFileSize { get; private set; }
    public string SyncId { get; private set; } = string.Empty;
    public string PageLinkPath { get; private set; } = string.Empty;
    public string ColumnRatios { get; private set; } = string.Empty;
    public string GridId { get; private set; } = string.Empty;
    public string GridViewId { get; private set; } = string.Empty;

    public string DisplayMarker => Type == "numberedList" ? _numberMarker : Marker;

    public void SetNumber(int number)
    {
        var marker = number + ".";
        if (_numberMarker == marker) return;
        _numberMarker = marker;
        OnPropertyChanged(nameof(DisplayMarker));
    }

    public int ColumnCount
    {
        get => _columnCount;
        private set => SetProperty(ref _columnCount, value);
    }

    public List<string> TableColumns { get; } = new();
    public List<TableRowViewModel> TableRows { get; } = new();
    private int _tableHash;

    /// <summary>Update the view model in place so existing visuals are kept.</summary>
    public void Sync(Block block)
    {
        ParentId = block.ParentId;
        Type = BlockTypes.Name(block.Type);
        HeadingLevel = block.HeadingLevel;
        Text = block.Text;
        var spans = block.Spans;
        if (!spans.SequenceEqual(_engineSpans))
        {
            _engineSpans = spans;
            _inlineDirty = true;
        }

        var meta = block.Metadata;
        Checked = MetaBool(meta, "checked");
        CodeLanguage = MetaStr(meta, "codeLanguage");
        CalloutType = MetaStr(meta, "calloutType");
        ImageSource = MetaStr(meta, "imageSource");
        ImageWidthRatio = MetaDouble(meta, "imageWidthRatio", 1.0);
        MediaUrl = MetaStr(meta, "url");
        MediaTitle = MetaStr(meta, "title");
        MediaDescription = MetaStr(meta, "description");
        MediaThumbnail = MetaStr(meta, "thumbnail");
        MediaFileSize = MetaInt(meta, "fileSize");
        SyncId = MetaStr(meta, "syncId");
        PageLinkPath = MetaStr(meta, "pagePath");
        ColumnRatios = MetaStr(meta, "columnRatios");
        var gid = MetaStr(meta, "gridId");
        GridId = gid.Length > 0 ? gid : MetaStr(meta, "databaseId");
        GridViewId = MetaStr(meta, "viewId");
        ColumnCount = MetaInt(meta, "columns");
        IsCollapsed = MetaBool(meta, "collapsed");
        Align = MetaStr(meta, "align") switch
        {
            "center" => "center",
            "right" => "right",
            _ => "left"
        };
        TextColor = MetaStr(meta, Block.TextColorMetadataKey);
        HighlightColor = MetaStr(meta, Block.HighlightColorMetadataKey);

        var tableObj = meta.TryGetValue("table", out var tableVal) && tableVal is not null
            ? Json.FromVariant(tableVal) as JsonObject
            : null;
        SyncTable(tableObj);
    }

    private static int ComputeTableHash(JsonObject? table)
    {
        if (table is null) return 0;
        var hc = new HashCode();
        if (Json.Get(table, "columns") is JsonArray cols)
        {
            hc.Add(cols.Count);
            foreach (var c in cols)
                if (c is JsonObject co) hc.Add(Json.Str(Json.Get(co, "id")), StringComparer.Ordinal);
        }
        if (Json.Get(table, "rows") is JsonArray rows)
        {
            hc.Add(rows.Count);
            foreach (var r in rows)
            {
                if (r is not JsonObject ro) continue;
                hc.Add(Json.Str(Json.Get(ro, "id")), StringComparer.Ordinal);
                if (Json.Get(ro, "cells") is JsonObject cells)
                {
                    hc.Add(cells.Count);
                    foreach (var kv in cells)
                    {
                        hc.Add(kv.Key, StringComparer.Ordinal);
                        hc.Add(Json.Str(kv.Value), StringComparer.Ordinal);
                    }
                }
            }
        }
        var h = hc.ToHashCode();
        return h == 0 ? 1 : h;
    }

    private void SyncTable(JsonObject? table)
    {
        if (table is null && _tableHash == 0) return;
        var hash = ComputeTableHash(table);
        if (hash == _tableHash) return;
        _tableHash = hash;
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
                        for (var colIdx = 0; colIdx < TableColumns.Count; colIdx++)
                        {
                            var columnId = TableColumns[colIdx];
                            rowModel.Cells.Add(new TableCellViewModel
                            {
                                RowId = rowModel.Id,
                                ColumnId = columnId,
                                ColumnIndex = colIdx,
                                Text = Json.Str(Json.Get(cells, columnId))
                            });
                        }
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
