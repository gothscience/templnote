using Silk.NET.Direct2D;
using Silk.NET.Maths;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Engine;

namespace Templnote.App.Editor;

/// <summary>
/// Full-featured GPU-rendered block editor surface backed by DirectWrite + Direct2D.
/// Supports exact DirectWrite caret/selection hit-testing, inline markdown spans,
/// syntax reveal, alignment, tables, columns, images, math/diagram/chart blocks,
/// keyboard navigation, floating selection toolbar, Ctrl+K link input, '/' slash
/// command menu, '[[wiki link]]' suggestions, and drag-to-reorder blocks.
/// </summary>
public sealed unsafe partial class GpuEditorSurface : IDisposable, IEditorAutomationHost
{
    private sealed record BlockHitBox(
        BlockViewModel Block,
        GpuRect TextRect,
        GpuRect RowRect,
        nint Layout,
        float FontSize,
        int DocIndex);

    private sealed record CachedFormattedLayout(
        string Text,
        string Prefix,
        string Font,
        float FontSize,
        int WidthBucket,
        bool Bold,
        string Align,
        int RevealedHash,
        int SpansHash,
        bool IsDark,
        uint AccentRgb,
        string CodeFont,
        string MathFont,
        nint Layout);

    private sealed record CachedBlockHeight(
        float Width,
        string Text,
        bool Focused,
        string Font,
        float FontSize,
        float Height,
        int StructuralHash = 0);

    private readonly List<BlockHitBox> _blockHitBoxes = new();
    private readonly Dictionary<string, CachedBlockHeight> _heightCache = new(StringComparer.Ordinal);
    private float _lastEditorScaleFactor = -1f;

    /// <summary>
    /// Relative editor scale: the UI scale is applied globally via effective
    /// DPI, so editor layouts are pre-scaled by editorScale/uiScale here.
    /// </summary>
    private static float ComputeEditorScaleFactor()
    {
        var prefs = Preferences.Instance;
        return prefs.EditorScale / Math.Max(0.1f, prefs.UiScale);
    }
    private readonly Dictionary<string, CachedFormattedLayout> _formattedLayoutCache = new(StringComparer.Ordinal);
    private readonly List<(GpuRect Rect, Action OnClick)> _overlayTargets = new();
    private readonly List<(GpuRect Rect, string BlockId)> _dragHandles = new();
    private readonly CommandMenuViewModel _commandMenu = new();
    private readonly Guid _instanceId = Guid.NewGuid();

    private DocumentSessionViewModel? _document;
    private string _focusedBlockId = string.Empty;
    private int _caretIndex;
    private int _selectionAnchor;
    private bool _isSelectingText;

    public void ClearFocus()
    {
        _focusedBlockId = string.Empty;
        _caretIndex = 0;
        _selectionAnchor = 0;
        _isSelectingText = false;
    }
    private float _scrollY;
    private bool _scrollToFocusedBlock;

    public static event Action<string>? ImagePreviewRequested;
    public static event Action<string>? SubpageOpenRequested;
    public static event Action<string>? GridRowOpenRequested;
    public static event Action<string?>? BreadcrumbNavigateRequested;

    // Page header, cover reposition, icon picker & property prompt state
    private bool _draggingCover;
    private GpuRect _coverHitRect;
    private float _coverRepositionStartY;
    private float _coverRepositionStartOffset;
    private bool _iconPickerOpen;
    private GpuRect _iconPickerAnchor;
    private string _emojiSearchInput = string.Empty;
    private int _emojiSearchCaret;
    private int _emojiCategoryIndex;
    private int _emojiSelectedIndex;
    private float _emojiScrollY;
    private float _emojiMaxScrollY;
    private string _emojiFilterQuery = "\0";
    private int _emojiFilterCat = -1;
    private readonly List<FluentEmojiEntry> _emojiFiltered = new(1650);
    private bool _tagMenuOpen;
    private GpuRect _tagMenuAnchor;
    private int _tagFocusField; // 0 = + New Tag, 1 = Browse all Tags, 2 = Wrapped Tag Grid
    private string _tagNewInput = string.Empty;
    private int _tagNewCaret;
    private string _tagSearchInput = string.Empty;
    private int _tagSearchCaret;
    private int _tagSelectedIndex;
    private float _tagScrollY;
    private float _tagMaxScrollY;
    private readonly List<string> _tagGridItems = new();
    private readonly List<int> _tagGridRowStarts = new();
    private readonly HashSet<string> _tagRemoving = new(StringComparer.OrdinalIgnoreCase);
    private string? _jumpHighlightBlockId;
    private float _jumpHighlightAlpha;

    // Synced block inline edit & subpage summary cache
    private string? _editingSyncedBlockId;
    private string _editingSyncedText = string.Empty;
    private readonly Dictionary<string, (DateTime UtcWrite, Templnote.Core.SubpageInfo? Info)> _subpageSummaryCache = new(StringComparer.OrdinalIgnoreCase);

    // Columns resize state
    private string? _resizingColumnsBlockId;
    private int _resizingColumnsDividerIdx = -1;
    private float _resizingColumnsStartX;
    private float _resizingColumnsWidth;
    private float[]? _resizingColumnsStartRatios;
    private readonly Dictionary<string, float[]> _columnRatiosCache = new();
    private readonly List<(GpuRect Rect, string BlockId, int DividerIdx, float TotalW, float[] Ratios)> _columnResizeHandles = new();

    // Image resize, caption & media URL prompt state
    private string? _resizingImageBlockId;
    private int _resizingImageEdge;
    private float _resizingImageStartX;
    private double _resizingImageStartRatio;
    private float _resizingImageMaxW;
    private readonly List<(GpuRect Rect, string BlockId, int Edge, float MaxW, double StartRatio)> _imageResizeHandles = new();
    private string? _editingCaptionBlockId;
    private string _editingCaptionText = string.Empty;
    private int _editingCaptionCaret;
    private string? _mediaPromptBlockId;
    private string _mediaPromptInput = string.Empty;

    // Table cell editing state
    private string _editingTableBlockId = string.Empty;
    private string _editingRowId = string.Empty;
    private string _editingColId = string.Empty;
    private string _editingCellText = string.Empty;
    private int _editingCellCaret;
    private float? _editingCellAbsY;
    private readonly Dictionary<string, float[]> _tableColRatios = new();
    private string? _resizingTableBlockId;
    private int _resizingColIndex = -1;
    private float _resizingStartX;
    private float _resizingStartLeftW;
    private float _resizingStartRightW;
    private float _resizingTableW;

    // Ctrl+K link input state
    private bool _linkInputOpen;
    private string _linkUrlInput = string.Empty;

    // Drag-to-reorder & block selection state
    private string? _draggingBlockId;
    private string? _pendingHandleBlockId;
    private float _handleDownY;
    private float _dragPointerY;
    private string? _hoveredBlockId;
    private string? _lastSelectedBlockId;
    private readonly HashSet<string> _selectedBlockIds = new(StringComparer.Ordinal);
    private readonly HashSet<string> _settlingBlockIds = new(StringComparer.Ordinal);
    private bool _isMarqueeSelecting;
    private float _marqueeStartY;
    private float _marqueeEndY;
    private string? _textDragAnchorBlockId;
    private GpuRect _lastBounds;
    private float _lastPaperX;

    // Slash command menu state
    private bool _slashMenuOpen;
    private int _slashStartPos;
    private int _slashScrollOffset;

    // [[wiki link]] suggestion state
    private bool _linkMenuOpen;
    private int _linkStartPos;
    private int _linkSelectedIndex;
    private List<string> _linkMatches = new();

    private float _maxScrollY;

    public DocumentSessionViewModel? Document => _document;

    private void ClearFormattedLayoutCache()
    {
        foreach (var entry in _formattedLayoutCache.Values)
            if (entry.Layout != 0) DWriteCom.Release(entry.Layout);
        _formattedLayoutCache.Clear();
    }

    public void Dispose()
    {
        _blockHitBoxes.Clear();
        _columnRatiosCache.Clear();
        _subpageSummaryCache.Clear();
        ClearFormattedLayoutCache();
    }

    private void ClearHitBoxes() => _blockHitBoxes.Clear();

    private void ApplyPendingFocus(DocumentSessionViewModel? doc)
    {
        if (doc is null || string.IsNullOrEmpty(doc.PendingFocusId)) return;
        _focusedBlockId = doc.PendingFocusId;
        var target = doc.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
        if (target is not null)
        {
            var pos = doc.PendingFocusPosition < 0
                ? target.Text.Length
                : Math.Clamp(doc.PendingFocusPosition, 0, target.Text.Length);
            var anchor = doc.PendingFocusAnchor < 0
                ? pos
                : Math.Clamp(doc.PendingFocusAnchor, 0, target.Text.Length);
            _caretIndex = pos;
            _selectionAnchor = anchor;
            _scrollToFocusedBlock = true;
        }
        doc.ClearFocusRequest();
    }

    public void SetDocument(DocumentSessionViewModel? doc)
    {
        if (ReferenceEquals(_document, doc))
        {
            ApplyPendingFocus(doc);
            return;
        }
        _document = doc;
        WireAutomationSnapshot(doc);
        _heightCache.Clear();
        ClearFormattedLayoutCache();
        _scrollY = 0;
        Program.Motion.SetScroll($"editor.{_instanceId}.scrollY", 0f);
        _maxScrollY = 0;
        _slashMenuOpen = false;
        _linkMenuOpen = false;
        _linkInputOpen = false;
        _editingTableBlockId = string.Empty;
        _draggingBlockId = null;
        _draggingCover = false;
        CloseGridPopovers();
        _coverHitRect = default;
        _iconPickerOpen = false;
        _tagMenuOpen = false;
        _tagRemoving.Clear();
        _editingSyncedBlockId = null;
        _jumpHighlightBlockId = null;
        _columnRatiosCache.Clear();
        _subpageSummaryCache.Clear();
        _focusedBlockId = _document?.Blocks.FirstOrDefault()?.Id ?? string.Empty;
        _caretIndex = 0;
        _selectionAnchor = 0;
        ApplyPendingFocus(doc);
    }

    private int SelStart => Math.Min(_caretIndex, _selectionAnchor);
    private int SelEnd => Math.Max(_caretIndex, _selectionAnchor);
    private bool HasSelection => _caretIndex != _selectionAnchor;

    private sealed record TypewriterEntry(string BlockId, int StartVisible, int TargetLength);
    private readonly List<TypewriterEntry> _twQueue = new();
    private readonly Dictionary<string, int> _twBlockLimits = new(StringComparer.Ordinal);
    private int _twIndex;
    private int _twVisibleChars;
    private double _twCharAcc;
    private double _twPauseRemaining;
    private long _twLastTickMs;
    private bool _twUserScrolled;

    public bool IsTypewriterActive => _twQueue.Count > 0 && _twIndex < _twQueue.Count;

    public void StartTypewriterReveal(IReadOnlyList<(string Id, string Text)> beforeBlocks)
    {
        if (_document is null || !Preferences.Instance.TypewriterAiEdits || MotionEngine.IsReducedMotion)
        {
            CompleteTypewriterReveal();
            return;
        }

        _twQueue.Clear();
        _twBlockLimits.Clear();

        var beforeById = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var (id, text) in beforeBlocks)
            beforeById[id] = text;

        var blocks = _document.Blocks;
        for (int i = 0; i < blocks.Count; i++)
        {
            var b = blocks[i];
            if (b.Type is "image" or "divider") continue;

            string prevText = string.Empty;
            if (beforeById.TryGetValue(b.Id, out var byIdText))
                prevText = byIdText;
            else if (i < beforeBlocks.Count)
                prevText = beforeBlocks[i].Text;

            int commonPrefix = 0;
            int minLen = Math.Min(prevText.Length, b.DisplayText.Length);
            while (commonPrefix < minLen && prevText[commonPrefix] == b.DisplayText[commonPrefix])
                commonPrefix++;

            if (commonPrefix < b.DisplayText.Length)
                _twQueue.Add(new TypewriterEntry(b.Id, commonPrefix, b.DisplayText.Length));
        }

        if (_twQueue.Count == 0)
            return;

        _twIndex = 0;
        _twVisibleChars = _twQueue[0].StartVisible;
        _twCharAcc = 0;
        _twPauseRemaining = 0.14;
        _twLastTickMs = Environment.TickCount64;
        _twUserScrolled = false;

        for (int i = 0; i < _twQueue.Count; i++)
            _twBlockLimits[_twQueue[i].BlockId] = _twQueue[i].StartVisible;
        Program.Motion.RequestFrame();
    }

    public void CompleteTypewriterReveal()
    {
        _twQueue.Clear();
        _twBlockLimits.Clear();
        _twIndex = 0;
        _twCharAcc = 0;
        _twPauseRemaining = 0;
    }

    private void AdvanceTypewriter()
    {
        if (!IsTypewriterActive) return;

        var now = Environment.TickCount64;
        var dt = Math.Clamp((now - _twLastTickMs) / 1000.0, 0.0, 0.1);
        _twLastTickMs = now;

        if (_twPauseRemaining > 0)
        {
            _twPauseRemaining = Math.Max(0, _twPauseRemaining - dt);
            Program.Motion.RequestFrame();
            return;
        }

        var cur = _twQueue[_twIndex];
        _twCharAcc += dt * 110.0;
        int step = (int)_twCharAcc;
        if (step <= 0)
        {
            Program.Motion.RequestFrame();
            return;
        }
        _twCharAcc -= step;
        _twVisibleChars += step;

        if (_twVisibleChars >= cur.TargetLength)
        {
            _twBlockLimits.Remove(cur.BlockId);
            _twIndex++;
            if (_twIndex < _twQueue.Count)
            {
                _twVisibleChars = _twQueue[_twIndex].StartVisible;
                _twPauseRemaining = 0.25;
                _twBlockLimits[_twQueue[_twIndex].BlockId] = _twVisibleChars;
                Program.Motion.RequestFrame();
            }
            else
            {
                CompleteTypewriterReveal();
            }
        }
        else
        {
            _twBlockLimits[cur.BlockId] = _twVisibleChars;
            Program.Motion.RequestFrame();
        }
    }

    public void Render(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache images, GpuRect bounds, ThemePalette theme, bool isActivePane = true)
    {
        var factor = ComputeEditorScaleFactor();
        if (Math.Abs(factor - _lastEditorScaleFactor) > 0.0001f)
        {
            _heightCache.Clear();
            _lastEditorScaleFactor = factor;
        }
        cache.EditorScalingEnabled = true;
        cache.EditorScaleFactor = factor;
        GpuDraw.PushClip(gpu, bounds);
        try
        {
            RenderCore(gpu, cache, icons, images, bounds, theme, isActivePane);
        }
        finally
        {
            cache.EditorScalingEnabled = false;
            GpuDraw.PopClip(gpu);
        }
    }

    private void RenderCore(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache images, GpuRect bounds, ThemePalette theme, bool isActivePane)
    {
        GpuDraw.FillRoundedRect(gpu, bounds, 6f, theme.GetPageSurfaceBackground(Preferences.Instance.PageSurfaceOpacity));
        GpuDraw.DrawRoundedRect(gpu, bounds, 6f, theme.Border);

        ClearHitBoxes();
        _overlayTargets.Clear();
        _dragHandles.Clear();
        _imageResizeHandles.Clear();
        _columnResizeHandles.Clear();
        _gridResizeHandles.Clear();
        _gridBodyRects.Clear();
        _gridSelectionTargets.Clear();
        _scrollY = Program.Motion.Scroll($"editor.{_instanceId}.scrollY", 0f, _maxScrollY);
        AdvanceTypewriter();
        string? activeTwBlockId = IsTypewriterActive ? _twQueue[_twIndex].BlockId : null;
        float? activeTwBottomAbsY = null;

        if (_document is null)
        {
            GpuDraw.DrawText(gpu, cache, "Open a note from the explorer or click + to start writing.",
                new GpuRect(bounds.X + 32, bounds.Y + 40, bounds.Width - 64, 28),
                theme.TextSecondary, 14f, Preferences.Instance.ResolveFontFamily(Preferences.Instance.FontFamily));
            return;
        }

        if (_document.Blocks.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "Start writing…",
                new GpuRect(bounds.X + 48, bounds.Y + 40, bounds.Width - 96, 28),
                theme.TextMuted, 16f, Preferences.Instance.ResolveFontFamily(Preferences.Instance.FontFamily));
            return;
        }

        var targetPaperW = _document.EffectiveFullWidth
            ? Math.Max(40f, bounds.Width - 32f)
            : Math.Min((float)_document.EditorWidth, Math.Max(40f, bounds.Width - 16f));
        var paperWidth = Program.Motion.Spring($"editor.{_instanceId}.paperW", targetPaperW, 240f, 26f);
        paperWidth = Math.Min(paperWidth, Math.Max(40f, bounds.Width - 16f));
        var paperX = bounds.X + (bounds.Width - paperWidth) * 0.5f;
        var y = bounds.Y + 20f - _scrollY;
        var editorScaleFactor = ComputeEditorScaleFactor();

        GpuRect? focusedBlockRect = null;
        float? focusedBlockAbsY = null;
        float caretScreenX = 0, caretScreenY = 0;

        var viewTop = bounds.Y;
        var viewBottom = bounds.Y + bounds.Height;
        const float overscan = 120f;

        float topFadeH = Math.Clamp(_scrollY / 24f, 0f, 1f) * 34f;
        float botFadeH = Math.Clamp((_maxScrollY - _scrollY) / 24f, 0f, 1f) * 34f;
        var fadeBounds = new GpuRect(bounds.X + 1f, bounds.Y + 1f, Math.Max(0f, bounds.Width - 2f), Math.Max(0f, bounds.Height - 2f));
        bool edgeLayerPushed = GpuDraw.PushVerticalEdgeFadeLayer(gpu, fadeBounds, topFadeH, botFadeH);
        try
        {
        y = RenderPageHeader(gpu, cache, icons, images, bounds, paperX, paperWidth, y, theme);

        for (var docIndex = 0; docIndex < _document.Blocks.Count; docIndex++)
        {
            var block = _document.Blocks[docIndex];
            var fontSize = (float)block.FontSize * (_document.EffectiveSmallText && block.Type != "heading" ? 0.875f : 1f);
            var isBold = block.IsBold;
            var fontName = block.Type is "code" or "diagram" or "chart" or "math"
                ? block.FontFamily
                : _document.EffectiveFontFamily;
            var indent = (float)block.BlockIndent;
            var isMultilineCode = block.Type == "code" && block.Text.Contains('\n');
            var textX = paperX + 40f + indent + (isMultilineCode ? 26f : 0f);
            var textW = Math.Max(20f, paperWidth - 52f - indent - (isMultilineCode ? 26f : 0f));

            if (IsStructuralBlockType(block.Type))
            {
                if (block.Id == _focusedBlockId)
                    focusedBlockAbsY = y + _scrollY;
                var sourceBlock = _document.Host.Session.Document.Blocks[docIndex];
                var structuralHash = HashCode.Combine(block.Type, block.Text, sourceBlock.Metadata.Count,
                    sourceBlock.Metadata.TryGetValue("rows", out var rows) ? rows?.GetHashCode() ?? 0 : 0,
                    sourceBlock.Metadata.TryGetValue("columns", out var columns) ? columns?.GetHashCode() ?? 0 : 0);
                if (_heightCache.TryGetValue(block.Id, out var sc) && Math.Abs(sc.Width - textW) < 0.5f &&
                    sc.StructuralHash == structuralHash &&
                    block.Type != "tableOfContents" &&
                    (y + sc.Height < viewTop - overscan || y > viewBottom + overscan))
                {
                    y += sc.Height + (float)block.BlockSpacing;
                    continue;
                }
                if (block.Id == _hoveredBlockId)
                {
                    var gripRect = new GpuRect(paperX + 8f, y + 3f, 16f, 18f);
                    icons.DrawIcon("ic_fluent_re_order_dots_vertical_16_regular.svg", gripRect.X, gripRect.Y, 14f,
                        _selectedBlockIds.Contains(block.Id) ? theme.Accent : theme.TextMuted);
                    _dragHandles.Add((gripRect, block.Id));
                }
                if (block.Id == _editingTableBlockId)
                    _editingCellAbsY = null;
                var structH = RenderStructuralBlock(gpu, cache, icons, images, block, textX, y, textW, theme);
                if (block.Id == _focusedBlockId && _editingCellAbsY is { } cellAbsY)
                    focusedBlockAbsY = cellAbsY;
                var structRowRect = new GpuRect(paperX + 8f, y, paperWidth - 16f, structH);
                _blockHitBoxes.Add(new BlockHitBox(block, new GpuRect(textX, y, textW, structH), structRowRect, 0, fontSize, docIndex));
                _heightCache[block.Id] = new CachedBlockHeight(textW, block.Text, false, fontName, fontSize, structH, structuralHash);
                y += structH + (float)block.BlockSpacing;
                continue;
            }

            var isFocused = block.Id == _focusedBlockId;
            block.IsFocused = isFocused;
            if (isFocused)
                focusedBlockAbsY = y + _scrollY;
            if (isFocused && block.IsListLike)
            {
                textX -= 8f;
                textW += 8f;
            }

            float knownH;
            if (_heightCache.TryGetValue(block.Id, out var cached) &&
                Math.Abs(cached.Width - textW) < 0.5f &&
                cached.Focused == isFocused &&
                Math.Abs(cached.FontSize - fontSize) < 0.1f &&
                string.Equals(cached.Font, fontName, StringComparison.Ordinal) &&
                string.Equals(cached.Text, block.Text, StringComparison.Ordinal))
            {
                knownH = cached.Height;
            }
            else
            {
                knownH = EstimateBlockHeight(block.Text, textW, fontSize * editorScaleFactor);
            }

            if (y + knownH < viewTop - overscan || y > viewBottom + overscan)
            {
                y += knownH + (float)block.BlockSpacing;
                continue;
            }

            if (!isFocused)
                block.SetRevealedSpan(-1);
            else if (HasSelection)
                block.SetRevealedSpans(block.Inline.SpansInRange(SelStart, SelEnd));
            else
                block.SetRevealedSpan(block.Inline.SpanAtRaw(_caretIndex));

            var layout = CreateFormattedLayout(gpu, cache, block, fontName, fontSize, textW, isBold, theme);

            float textH = fontSize + 10f;
            if (DWriteCom.GetMetrics(layout, out var metrics) >= 0)
                textH = Math.Max(fontSize + 8f, metrics.Height + 6f);

            _heightCache[block.Id] = new CachedBlockHeight(textW, block.Text, isFocused, fontName, fontSize, textH);

            var rowRect = new GpuRect(paperX + 8f, y, paperWidth - 16f, textH);
            var textRect = new GpuRect(textX, y, textW, textH);
            _blockHitBoxes.Add(new BlockHitBox(block, textRect, rowRect, layout, fontSize, docIndex));

            if (rowRect.Y + rowRect.Height >= bounds.Y && rowRect.Y <= bounds.Y + bounds.Height)
            {
                if (block.DebugBorderVisible)
                {
                    var dbgColor = block.Id == _focusedBlockId ? theme.Accent : GpuColor.FromHex(0xEF4444, 0.8f);
                    GpuDraw.DrawRect(gpu, textRect, dbgColor, 1f);
                }

                // Gutter drag handle and accent bar reveal with a short, critically
                // damped fade + slide. Both share the same speeds so they read as one
                // hover affordance; the bar fades out while the block is part of the
                // multi-block selection, where the lifted card already marks it.
                bool blockHovered = block.Id == _hoveredBlockId;
                bool blockSelected = _selectedBlockIds.Contains(block.Id);
                float gripAppear = Program.Motion.Damp(
                    $"editor.hover.{block.Id}", blockHovered ? 1f : 0f, blockHovered ? 20f : 14f);
                float barAppear = Program.Motion.Damp(
                    $"editor.hoverBar.{block.Id}", blockHovered && !blockSelected ? 1f : 0f,
                    blockHovered && !blockSelected ? 20f : 14f);
                if (gripAppear > 0.005f)
                {
                    var gripColor = blockSelected ? theme.Accent : theme.TextMuted;
                    var gripRect = new GpuRect(paperX + 8f - 3f * (1f - gripAppear), y + 3f, 16f, 18f);
                    icons.DrawIcon("ic_fluent_re_order_dots_vertical_16_regular.svg", gripRect.X, gripRect.Y, 14f,
                        new GpuColor(gripColor.R, gripColor.G, gripColor.B, gripColor.A * gripAppear));
                    // Only the live hovered block is draggable; a fading-out copy is visual only.
                    if (blockHovered)
                        _dragHandles.Add((gripRect, block.Id));
                }
                if (barAppear > 0.005f)
                {
                    float fullBarH = Math.Max(0f, textH - 8f);
                    float barH = fullBarH * (0.6f + 0.4f * barAppear);
                    float barY = y + 4f + (fullBarH - barH) * 0.5f;
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(paperX + 26f, barY, 3f, barH), 1.5f,
                        new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, theme.Accent.A * barAppear));
                }
                DrawCommentPill(gpu, cache, block, paperX, y, theme);

                if (block.Id == _focusedBlockId)
                    focusedBlockRect = textRect;

                if (block.Type is "code" or "math" or "diagram" or "chart" or "frontmatter")
                {
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.CodeBackground);
                    GpuDraw.DrawRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.Border);
                    DrawCodeLineNumbers(gpu, cache, block, layout, textX, y, theme);
                    if (isFocused)
                    {
                        var fence = block.Type switch
                        {
                            "math" => "$$",
                            "diagram" => "```mermaid",
                            "chart" => "```chart",
                            "frontmatter" => "---",
                            _ => "```" + block.CodeLanguage
                        };
                        GpuDraw.DrawText(gpu, cache, fence, new GpuRect(textX + textW - 96f, y, 90f, 16f), theme.TextMuted, 9.5f, bold: true);
                    }
                    else if (block.Type != "code")
                        GpuDraw.DrawText(gpu, cache, block.Type.ToUpperInvariant(), new GpuRect(textX + textW - 70f, y, 64f, 16f), theme.TextMuted, 9.5f, bold: true);
                    if (block.Type == "code" && (blockHovered || isFocused))
                    {
                        var copyRect = new GpuRect(textX + textW - (isFocused ? 150f : 52f), y + 2f, 44f, 16f);
                        GpuDraw.FillRoundedRect(gpu, copyRect, 4f, theme.TabActiveBackground);
                        GpuDraw.DrawText(gpu, cache, "Copy", new GpuRect(copyRect.X, copyRect.Y + 1f, 44f, 14f), theme.TextSecondary, 9.5f);
                        var capturedCode = block.Text;
                        _overlayTargets.Add((copyRect, () => { Win32.SetClipboardText(Program.WindowHandle, capturedCode); if (_document is not null) _document.Status = "Code copied"; }));
                    }
                }
                if (block.Id == _jumpHighlightBlockId)
                {
                    _jumpHighlightAlpha *= MathF.Exp(-5f * Math.Max(0.001f, Program.Motion.DeltaTime));
                    if (_jumpHighlightAlpha > 0.01f)
                    {
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f,
                            new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, _jumpHighlightAlpha * 0.25f));
                        Program.Motion.RequestFrame();
                    }
                    else
                    {
                        _jumpHighlightBlockId = null;
                        _jumpHighlightAlpha = 0f;
                    }
                }

                var blockColorName = EffectiveTextColor(block);
                var markerColor = blockColorName.Length > 0 ? Phase0ColorBrush(blockColorName) : theme.TextSecondary;

                if (block.Type == "callout")
                {
                    var calloutKind = (block.CalloutType ?? "note").ToUpperInvariant();
                    var alertColor = calloutKind switch
                    {
                        "TIP" => GpuColor.FromHex(0x22C55E),
                        "IMPORTANT" => GpuColor.FromHex(0xA855F7),
                        "WARNING" => GpuColor.FromHex(0xF59E0B),
                        "CAUTION" => GpuColor.FromHex(0xEF4444),
                        _ => theme.Accent
                    };
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.CalloutBackground);
                    GpuDraw.FillRect(gpu, new GpuRect(textX - 8f, y - 2f, 3f, textH + 4f), alertColor);
                    var badge = isFocused ? $"> [!{calloutKind}]" : calloutKind;
                    GpuDraw.DrawText(gpu, cache, badge, new GpuRect(textX + textW - 96f, y, 90f, 16f), alertColor, 9.5f, bold: true);
                }
                else if (block.Type == "quote")
                {
                    GpuDraw.FillRect(gpu, new GpuRect(textX - 8f, y + 2f, 3f, textH - 4f), theme.TextMuted);
                }
                else if (block.Type == "bullet" && !isFocused)
                {
                    GpuDraw.DrawText(gpu, cache, "•", new GpuRect(textX - 14f, y, 14f, textH), markerColor, fontSize, fontName);
                }
                else if (block.Type == "numberedList" && !isFocused)
                {
                    GpuDraw.DrawText(gpu, cache, block.DisplayMarker, new GpuRect(textX - 16f, y, 16f, textH), markerColor, fontSize, fontName);
                }
                else if (block.Type == "todo")
                {
                    if (!isFocused)
                    {
                        var boxRect = new GpuRect(textX - 20f, y + 3f, 16f, 16f);
                        var iconName = block.Checked
                            ? "ic_fluent_checkbox_checked_16_regular.svg"
                            : "ic_fluent_checkbox_unchecked_16_regular.svg";
                        var iconColor = block.Checked ? theme.Accent : markerColor;
                        icons.DrawIcon(iconName, boxRect.X, boxRect.Y, 16f, iconColor);
                        var b = block;
                        _overlayTargets.Add((boxRect, () => _document.SetChecked(b, !b.Checked)));
                    }
                }
                else if (block.Type == "toggle" && !isFocused)
                {
                    var togRect = new GpuRect(textX - 20f, y + 2f, 16f, 16f);
                    GpuDraw.DrawText(gpu, cache, block.IsCollapsed ? "▸" : "▾", togRect, markerColor, 13f);
                    var b = block;
                    _overlayTargets.Add((togRect, () => _document.ToggleCollapsed(b.Id)));
                }

                var blockHighlight = EffectiveHighlightColor(block);
                if (blockHighlight.Length > 0)
                {
                    var hlBrush = Phase0ColorBrush(blockHighlight);
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f,
                        new GpuColor(hlBrush.R, hlBrush.G, hlBrush.B, theme.IsDark ? 0.35f : 0.45f));
                }

                if (block.Id == _focusedBlockId && HasSelection)
                {
                    var pLen = FocusedSyntaxPrefix(block).Length;
                    var dispStart = (uint)DisplayCaretPos(block, SelStart);
                    var dispEnd = (uint)DisplayCaretPos(block, SelEnd);
                    DrawSelectionHighlight(gpu, layout, textX, y, textW, dispStart, dispEnd, pLen + block.DisplayText.Length, theme.SelectionTint);
                }

                if (block.Type == "divider")
                {
                    GpuDraw.DrawLine(gpu, textX, y + 10f, textX + textW, y + 10f, theme.Border, 1f);
                }
                else
                {
                    var textColor = block.Type == "quote" ? theme.TextSecondary : theme.TextPrimary;
                    if (blockColorName.Length > 0) textColor = Phase0ColorBrush(blockColorName);
                    if (block.ChildOpacity < 0.99)
                        textColor = new GpuColor(textColor.R, textColor.G, textColor.B, (float)block.ChildOpacity);

                    DrawHighlightRects(gpu, layout, textX, y, textW, block, theme);
                    DrawSpellSquiggles(gpu, layout, textX, y, block);

                    gpu.Context->DrawTextLayout(
                        new Vector2D<float>(textX, y),
                        (IDWriteTextLayout*)layout,
                        (ID2D1Brush*)gpu.GetBrush(textColor.ToD2D()),
                        DrawTextOptions.EnableColorFont);
                }

                if (isActivePane && block.Id == _focusedBlockId)
                {
                    var pLen = FocusedSyntaxPrefix(block).Length;
                    var pos = (uint)Math.Clamp(DisplayCaretPos(block, _caretIndex), 0, pLen + block.DisplayText.Length);
                    if (DWriteCom.HitTestTextPosition(layout, pos, false, out var cx, out var cy, out var hm) >= 0)
                    {
                        caretScreenX = textX + cx;
                        caretScreenY = y + cy;
                        focusedBlockAbsY = caretScreenY + _scrollY;
                        var drawX = Program.Motion.Damp($"editor.{_instanceId}.caretX", caretScreenX, 22f);
                        var drawY = Program.Motion.Damp($"editor.{_instanceId}.caretY", caretScreenY, 22f);
                        var ch = Math.Max(fontSize + 4f, hm.Height);
                        var pulse = MotionEngine.IsReducedMotion
                            ? 1f
                            : 0.4f + 0.6f * (0.5f + 0.5f * MathF.Cos(Environment.TickCount64 * 0.0045f));
                        if (isActivePane && !MotionEngine.IsReducedMotion)
                            Program.Motion.RequestFrame();
                        var caretColor = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, theme.Accent.A * pulse);
                        GpuDraw.DrawLine(gpu, drawX, drawY, drawX, drawY + ch, caretColor, 1.5f);
                    }
                }
                if (block.Id == activeTwBlockId && _twBlockLimits.TryGetValue(block.Id, out var twCap))
                {
                    var pLen = FocusedSyntaxPrefix(block).Length;
                    var twPos = (uint)Math.Clamp(pLen + twCap, 0, pLen + block.DisplayText.Length);
                    if (DWriteCom.HitTestTextPosition(layout, twPos, false, out var tcx, out var tcy, out var thm) >= 0)
                    {
                        var tx = textX + tcx;
                        var ty = y + tcy;
                        var tch = Math.Max(fontSize + 4f, thm.Height);
                        GpuDraw.FillRoundedRect(gpu, new GpuRect(tx - 1f, ty, 3f, tch), 1.5f, theme.Accent);
                        activeTwBottomAbsY = y + _scrollY + textH;
                    }
                }
            }

            y += textH + (float)block.BlockSpacing;
        }

        if (activeTwBottomAbsY is { } twAbsY && !_twUserScrolled)
        {
            var twScreenBottom = twAbsY - _scrollY;
            if (twScreenBottom > bounds.Y + bounds.Height - 56f)
            {
                _scrollY = Math.Max(0f, twAbsY - (bounds.Y + bounds.Height - 72f));
                Program.Motion.SetScroll($"editor.{_instanceId}.scrollY", _scrollY);
            }
        }

        var contentHeight = (y + _scrollY) - (bounds.Y + 28f);
        _maxScrollY = Math.Max(0f, contentHeight - bounds.Height + 120f);
        var prevScrollY = _scrollY;
        if (_scrollToFocusedBlock)
        {
            _scrollToFocusedBlock = false;
            if (focusedBlockAbsY is { } absY)
            {
                float topPad = bounds.Y + 48f;
                float botPad = bounds.Y + bounds.Height - 56f;
                var screenY = absY - _scrollY;
                if (screenY < topPad)
                {
                    _scrollY = Math.Clamp(absY - topPad, 0f, _maxScrollY);
                    Program.Motion.SetScroll($"editor.{_instanceId}.scrollY", _scrollY);
                }
                else if (screenY > botPad)
                {
                    _scrollY = Math.Clamp(absY - botPad, 0f, _maxScrollY);
                    Program.Motion.SetScroll($"editor.{_instanceId}.scrollY", _scrollY);
                }
            }
        }
        if (MathF.Abs(_scrollY - prevScrollY) > 0.5f)
            Program.Motion.RequestFrame();

        _lastBounds = bounds;
        _lastPaperX = paperX;
        // Dim surroundings and draw unified lifted card(s) for contiguous selected/settling blocks on top
        float dimAlpha = Program.Motion.Damp($"editor.{_instanceId}.selDim", _selectedBlockIds.Count > 0 ? 1f : 0f, 12f);
        if (dimAlpha > 0.005f)
        {
            var scrimColor = theme.IsDark
                ? new GpuColor(0.03f, 0.03f, 0.05f, 0.42f * dimAlpha)
                : new GpuColor(0.88f, 0.89f, 0.91f, 0.48f * dimAlpha);
            GpuDraw.FillRect(gpu, bounds, scrimColor);
        }

        int hbIdx = 0;
        while (hbIdx < _blockHitBoxes.Count)
        {
            var firstHb = _blockHitBoxes[hbIdx];
            bool isSel = _selectedBlockIds.Contains(firstHb.Block.Id);
            if (!isSel && dimAlpha <= 0.005f)
            {
                hbIdx++;
                continue;
            }

            if (isSel)
            {
                int runEnd = hbIdx;
                while (runEnd + 1 < _blockHitBoxes.Count && _selectedBlockIds.Contains(_blockHitBoxes[runEnd + 1].Block.Id))
                    runEnd++;

                _settlingBlockIds.Add(firstHb.Block.Id);
                float lift = Program.Motion.Spring($"editor.lift.{firstHb.Block.Id}", 1f, 230f, 24f);
                if (lift > 0.005f)
                {
                    float minX = firstHb.TextRect.X;
                    float minY = firstHb.TextRect.Y;
                    float maxX = firstHb.TextRect.X + firstHb.TextRect.Width;
                    float maxY = firstHb.TextRect.Y + firstHb.TextRect.Height;
                    for (int k = hbIdx + 1; k <= runEnd; k++)
                    {
                        var r = _blockHitBoxes[k].TextRect;
                        minX = Math.Min(minX, r.X);
                        minY = Math.Min(minY, r.Y);
                        maxX = Math.Max(maxX, r.X + r.Width);
                        maxY = Math.Max(maxY, r.Y + r.Height);
                    }
                    float padX = 12f * lift;
                    float padY = 6f * lift;
                    float liftY = -3f * lift;
                    var cardRect = new GpuRect(minX - padX, minY - padY + liftY, (maxX - minX) + padX * 2f, (maxY - minY) + padY * 2f);
                    GpuDraw.FillElevatedCard(gpu, cardRect, 10f, theme, lift);
                    for (int k = hbIdx; k <= runEnd; k++)
                    {
                        var khb = _blockHitBoxes[k];
                        if (IsStructuralBlockType(khb.Block.Type))
                            RenderStructuralBlock(gpu, cache, icons, images, khb.Block, khb.TextRect.X, khb.TextRect.Y + liftY, khb.TextRect.Width, theme);
                        else if (khb.Layout != 0)
                        {
                            gpu.Context->DrawTextLayout(
                                new Vector2D<float>(khb.TextRect.X, khb.TextRect.Y + liftY),
                                (IDWriteTextLayout*)khb.Layout,
                                (ID2D1Brush*)gpu.GetBrush(theme.TextPrimary.ToD2D()),
                                DrawTextOptions.EnableColorFont);
                        }
                    }
                }
                hbIdx = runEnd + 1;
            }
            else if (_settlingBlockIds.Contains(firstHb.Block.Id))
            {
                float lift = Program.Motion.Spring($"editor.lift.{firstHb.Block.Id}", 0f, 230f, 24f);
                if (lift > 0.005f)
                {
                    float padX = 12f * lift;
                    float padY = 6f * lift;
                    float liftY = -3f * lift;
                    var cardRect = new GpuRect(
                        firstHb.TextRect.X - padX,
                        firstHb.TextRect.Y - padY + liftY,
                        firstHb.TextRect.Width + padX * 2f,
                        firstHb.TextRect.Height + padY * 2f);
                    GpuDraw.FillElevatedCard(gpu, cardRect, 10f, theme, lift);
                    if (IsStructuralBlockType(firstHb.Block.Type))
                        RenderStructuralBlock(gpu, cache, icons, images, firstHb.Block, firstHb.TextRect.X, firstHb.TextRect.Y + liftY, firstHb.TextRect.Width, theme);
                    else if (firstHb.Layout != 0)
                    {
                        gpu.Context->DrawTextLayout(
                            new Vector2D<float>(firstHb.TextRect.X, firstHb.TextRect.Y + liftY),
                            (IDWriteTextLayout*)firstHb.Layout,
                            (ID2D1Brush*)gpu.GetBrush(theme.TextPrimary.ToD2D()),
                            DrawTextOptions.EnableColorFont);
                    }
                }
                else
                {
                    _settlingBlockIds.Remove(firstHb.Block.Id);
                }
                hbIdx++;
            }
            else
            {
                hbIdx++;
            }
        }

        // Drag-to-reorder drop indicator
        if (_draggingBlockId is not null)
        {
            GpuDraw.FillRect(gpu, new GpuRect(paperX + 24f, _dragPointerY, paperWidth - 48f, 2f), theme.Accent);
        }
        }
        finally
        {
            if (edgeLayerPushed) GpuDraw.PopLayer(gpu);
        }

        bool selBarActive = HasSelection && focusedBlockRect is not null;
        if (selBarActive && focusedBlockRect is { } fRect)
        {
            _lastSelBarBlockRect = fRect;
            _lastSelBarCaretX = caretScreenX;
        }
        float selBarVis = Program.Motion.Damp($"editor.{_instanceId}.selBarVis", selBarActive ? 1f : 0f, 16f);
        if (selBarVis > 0.01f && _lastSelBarBlockRect is { } sbRect)
            RenderSelectionToolbar(gpu, cache, icons, sbRect, _lastSelBarCaretX, bounds, theme, selBarVis, selBarActive);
        else if (!selBarActive)
            _lastSelBarBlockRect = null;

        if (_linkInputOpen && focusedBlockRect is { } lRect)
            RenderLinkUrlPrompt(gpu, cache, lRect, bounds, theme);

        RenderGridPopovers(gpu, cache, icons, bounds, theme);

        float iconPickerVis = Program.Motion.Damp($"editor.{_instanceId}.iconPickerVis", _iconPickerOpen ? 1f : 0f, 18f);
        if (iconPickerVis > 0.02f)
            RenderIconPickerPopover(gpu, cache, icons, images, bounds, theme, iconPickerVis);
        float tagMenuVis = Program.Motion.Damp($"editor.{_instanceId}.tagMenuVis", _tagMenuOpen ? 1f : 0f, 18f);
        if (tagMenuVis > 0.02f)
            RenderTagMenuPopover(gpu, cache, icons, bounds, theme, tagMenuVis);
        if (_editingSyncedBlockId is not null)
            RenderFloatingInputPrompt(gpu, cache, bounds, theme, "Edit synced block (Enter to save)", _editingSyncedText);

        if (_slashMenuOpen)
        {
            var focused = _document?.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
            if (focused is null || _slashStartPos < 0 || _slashStartPos >= focused.Text.Length || focused.Text[_slashStartPos] != '/' || _caretIndex <= _slashStartPos)
                _slashMenuOpen = false;
        }
        bool slashActive = _slashMenuOpen && _commandMenu.Items.Count > 0;
        if (slashActive)
        {
            _lastSlashCaretX = caretScreenX;
            _lastSlashCaretY = caretScreenY;
        }
        float slashVis = Program.Motion.Damp($"editor.{_instanceId}.slashVis", slashActive ? 1f : 0f, 16f);
        if (slashVis > 0.01f)
            RenderSlashMenu(gpu, cache, icons, _lastSlashCaretX, _lastSlashCaretY, bounds, theme, slashVis, slashActive);

        if (_linkMenuOpen && _linkMatches.Count > 0)
            RenderLinkMenu(gpu, cache, caretScreenX, caretScreenY, bounds, theme);

        if (_mentionOpen && _mentionMatches.Count > 0)
            RenderMentionMenu(gpu, cache, caretScreenX, caretScreenY, bounds, theme);

        RefreshAutomationSnapshot();
        RenderPhase0Overlays(gpu, cache, icons, bounds, theme, true);

        bool aiThinking = Program.ViewModel.Harness.ActiveSession.IsRunning &&
                          string.Equals(_document?.DocumentPath, Program.ViewModel.ActiveDocument?.DocumentPath, StringComparison.OrdinalIgnoreCase);
        if (IsTypewriterActive || aiThinking)
        {
            var pillText = IsTypewriterActive && _twPauseRemaining <= 0
                ? "AI writing…"
                : "AI is thinking…";
            float pillW = IsTypewriterActive ? 168f : 126f;
            var pillRect = new GpuRect(bounds.X + bounds.Width - pillW - 18f, bounds.Y + 14f, pillW, 28f);
            GpuDraw.FillRoundedRect(gpu, pillRect, 14f, theme.SurfaceBackground with { A = 1f });
            GpuDraw.FillNeumorphicRaised(gpu, pillRect, 14f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.45f);
            GpuDraw.DrawRoundedRect(gpu, pillRect, 14f, theme.Border, 1f);

            var pulse = MotionEngine.IsReducedMotion
                ? 1f
                : 0.45f + 0.55f * (0.5f + 0.5f * MathF.Sin(Environment.TickCount64 * 0.006f));
            if (!MotionEngine.IsReducedMotion)
                Program.Motion.RequestFrame();
            GpuDraw.FillRoundedRect(gpu, new GpuRect(pillRect.X + 11f, pillRect.Y + 10f, 8f, 8f), 4f, theme.Accent with { A = pulse });
            GpuDraw.DrawText(gpu, cache, pillText, new GpuRect(pillRect.X + 24f, pillRect.Y + 6f, 96f, 16f), theme.TextPrimary, 11.5f, bold: true);

            if (IsTypewriterActive)
            {
                var skipRect = new GpuRect(pillRect.X + pillW - 44f, pillRect.Y + 4f, 38f, 20f);
                var skipHt = Program.Motion.Damp($"editor.{_instanceId}.twskip", skipRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, skipRect, 10f, theme, false, skipHt);
                GpuDraw.DrawText(gpu, cache, "Skip", new GpuRect(skipRect.X + 7f, skipRect.Y + 2f, 28f, 16f), theme.Accent, 11f, bold: true);
                _overlayTargets.Add((skipRect, CompleteTypewriterReveal));
            }
        }
    }

    private float[] GetTableColumnWidths(string blockId, int cols, float tableW)
    {
        if (!_tableColRatios.TryGetValue(blockId, out var ratios) || ratios.Length != cols)
        {
            ratios = new float[cols];
            for (int i = 0; i < cols; i++) ratios[i] = 1f / cols;
            _tableColRatios[blockId] = ratios;
        }
        var widths = new float[cols];
        for (int i = 0; i < cols; i++) widths[i] = Math.Max(72f, ratios[i] * tableW);
        return widths;
    }

    private float RenderTableBlock(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        var cols = Math.Max(1, block.TableColumns.Count);
        float tableW = Math.Max(180f, w - 22f);
        var colWidths = GetTableColumnWidths(block.Id, cols, tableW);
        float actualTableW = colWidths.Sum();

        // Measure per-row dynamic heights based on wrapped cell content
        var rowHeights = new float[block.TableRows.Count];
        float totalH = 0f;
        for (int r = 0; r < block.TableRows.Count; r++)
        {
            var row = block.TableRows[r];
            float maxH = 18f;
            for (int c = 0; c < cols; c++)
            {
                var colId = block.TableColumns[c];
                var cell = row.Cells.FirstOrDefault(cc => cc.ColumnId == colId);
                var isEditing = _editingTableBlockId == block.Id && _editingRowId == row.Id && _editingColId == colId;
                var raw = isEditing ? _editingCellText : (cell?.Text ?? string.Empty);
                var display = isEditing ? raw : raw.Replace("**", string.Empty).Replace("`", string.Empty);
                if (!string.IsNullOrEmpty(display))
                {
                    var layout = cache.GetOrCreateLayout(display, Templnote.Core.Preferences.Instance.SansFont, 12f, Math.Max(24f, colWidths[c] - 16f), bold: r == 0, noWrap: false);
                    if (DWriteCom.GetMetrics(layout, out var m) >= 0)
                        maxH = Math.Max(maxH, m.Height);
                }
            }
            rowHeights[r] = Math.Max(32f, maxH + 14f);
            totalH += rowHeights[r];
        }

        var tableRect = new GpuRect(x, y, actualTableW, totalH);
        var hoverZone = new GpuRect(x - 16f, y - 16f, actualTableW + 40f, totalH + 40f);
        bool isTableHovered = hoverZone.Contains(_hoverX, _hoverY) || _resizingTableBlockId == block.Id;

        // Clean Notion-style table: internal row & column dividers only (no outer border)
        if (block.TableRows.Count > 0)
        {
            var hdrRect = new GpuRect(x, y, actualTableW, rowHeights[0]);
            GpuDraw.DrawLine(gpu, x, hdrRect.Y + hdrRect.Height, x + actualTableW, hdrRect.Y + hdrRect.Height, theme.Border, 1f);
        }

        float curY = y;
        for (int r = 0; r < block.TableRows.Count; r++)
        {
            var row = block.TableRows[r];
            float rowH = rowHeights[r];
            float curX = x;
            bool isRowHovered = isTableHovered && _hoverY >= curY && _hoverY < curY + rowH;

            for (int c = 0; c < cols; c++)
            {
                var colId = block.TableColumns[c];
                float colW = colWidths[c];
                var cellRect = new GpuRect(curX, curY, colW, rowH);
                var isEditing = _editingTableBlockId == block.Id && _editingRowId == row.Id && _editingColId == colId;
                if (isEditing)
                {
                    _editingCellAbsY = curY + _scrollY;
                    GpuDraw.FillRect(gpu, cellRect, theme.HoverBackground);
                    GpuDraw.DrawRect(gpu, cellRect, theme.Accent, 1.25f);
                }
                else
                {
                    if (c > 0) GpuDraw.DrawLine(gpu, curX, curY, curX, curY + rowH, theme.Border, 1f);
                    if (r > 0) GpuDraw.DrawLine(gpu, curX, curY, curX + colW, curY, theme.Border, 1f);
                }

                var cell = row.Cells.FirstOrDefault(cc => cc.ColumnId == colId);
                var raw = isEditing ? _editingCellText : (cell?.Text ?? string.Empty);
                bool hasBoldMarkers = raw.Contains("**", StringComparison.Ordinal);
                var display = isEditing ? raw : raw.Replace("**", string.Empty).Replace("`", string.Empty);
                var textRect = new GpuRect(cellRect.X + 8f, cellRect.Y + 7f, Math.Max(12f, cellRect.Width - 16f), Math.Max(16f, cellRect.Height - 14f));
                GpuDraw.PushClip(gpu, textRect);
                try
                {
                    GpuDraw.DrawText(gpu, cache, display, textRect, theme.TextPrimary, 12f, bold: r == 0 || (!isEditing && hasBoldMarkers), ellipsis: false);
                    if (isEditing)
                    {
                        int caretPos = Math.Clamp(_editingCellCaret, 0, display.Length);
                        float caretX = textRect.X;
                        if (caretPos > 0)
                        {
                            var font = Templnote.Core.Preferences.Instance.SansFont;
                            var layout = cache.GetOrCreateLayout(display, font, 12f, textRect.Width, noWrap: false);
                            if (layout != 0 && DWriteCom.HitTestTextPosition(layout, (uint)caretPos, false, out var hx, out _, out _) >= 0)
                                caretX = textRect.X + hx;
                        }
                        GpuDraw.FillRect(gpu, new GpuRect(caretX, textRect.Y + 1f, 1.5f, 15f), theme.Accent);
                    }
                }
                finally { GpuDraw.PopClip(gpu); }

                var rId = row.Id;
                var cId = colId;
                var initial = cell?.Text ?? string.Empty;
                _overlayTargets.Add((cellRect, () =>
                {
                    _editingTableBlockId = block.Id;
                    _editingRowId = rId;
                    _editingColId = cId;
                    _editingCellText = initial;
                    _editingCellCaret = initial.Length;
                }));
                curX += colW;
            }

            if (isRowHovered && block.TableRows.Count > 1)
            {
                var delRowBtn = new GpuRect(x - 16f, curY + (rowH - 14f) * 0.5f, 14f, 14f);
                GpuDraw.FillRoundedRect(gpu, delRowBtn, 4f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, "×", new GpuRect(delRowBtn.X + 3f, delRowBtn.Y - 1f, 10f, 14f), theme.TextMuted, 10.5f);
                var capturedRowId = row.Id;
                _overlayTargets.Add((delRowBtn, () => _document?.RemoveTableRow(block.Id, capturedRowId)));
            }

            curY += rowH;
        }

        GpuDraw.DrawRoundedRect(gpu, tableRect, 6f, theme.Border, 1f);

        // Draggable column dividers & hover column delete
        float divX = x;
        for (int c = 0; c < cols; c++)
        {
            if (isTableHovered && cols > 1 && _hoverX >= divX && _hoverX < divX + colWidths[c])
            {
                var delColBtn = new GpuRect(divX + (colWidths[c] - 14f) * 0.5f, y - 16f, 14f, 14f);
                GpuDraw.FillRoundedRect(gpu, delColBtn, 4f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, "×", new GpuRect(delColBtn.X + 3f, delColBtn.Y - 1f, 10f, 14f), theme.TextMuted, 10.5f);
                var capturedColId = block.TableColumns[c];
                _overlayTargets.Add((delColBtn, () => _document?.RemoveTableColumn(block.Id, capturedColId)));
            }

            if (c < cols - 1)
            {
                divX += colWidths[c];
                var divRect = new GpuRect(divX - 4f, y, 8f, totalH);
                bool divActive = divRect.Contains(_hoverX, _hoverY) || (_resizingTableBlockId == block.Id && _resizingColIndex == c);
                if (divActive)
                    GpuDraw.FillRect(gpu, new GpuRect(divX - 1f, y, 2f, totalH), theme.Accent);
                int capturedColIdx = c;
                float leftW = colWidths[c];
                float rightW = colWidths[c + 1];
                _overlayTargets.Add((divRect, () =>
                {
                    _resizingTableBlockId = block.Id;
                    _resizingColIndex = capturedColIdx;
                    _resizingStartX = _hoverX;
                    _resizingStartLeftW = leftW;
                    _resizingStartRightW = rightW;
                    _resizingTableW = actualTableW;
                }));
            }
        }

        // Hover-only + Row (bottom) and + Col (right) bars
        if (isTableHovered)
        {
            var addRowBar = new GpuRect(x, y + totalH + 3f, actualTableW, 16f);
            GpuDraw.FillInteractiveSurface(gpu, addRowBar, 4f, theme, false);
            GpuDraw.DrawText(gpu, cache, "+", new GpuRect(addRowBar.X + actualTableW * 0.5f - 4f, addRowBar.Y, 12f, 16f), theme.TextSecondary, 12f);
            _overlayTargets.Add((addRowBar, () => _document?.AddTableRow(block.Id)));

            var addColBar = new GpuRect(x + actualTableW + 3f, y, 16f, totalH);
            GpuDraw.FillInteractiveSurface(gpu, addColBar, 4f, theme, false);
            GpuDraw.DrawText(gpu, cache, "+", new GpuRect(addColBar.X + 4f, addColBar.Y + totalH * 0.5f - 8f, 12f, 16f), theme.TextSecondary, 12f);
            _overlayTargets.Add((addColBar, () => _document?.AddTableColumn(block.Id)));
        }

        return totalH + 22f;
    }

    private float RenderImageBlock(GpuDevice gpu, TextLayoutCache cache, WallpaperCache images, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        var targetW = w * (float)Math.Clamp(block.ImageWidthRatio, 0.2, 1.0);
        float imgX = block.Align switch
        {
            "center" => x + (w - targetW) * 0.5f,
            "right" => x + w - targetW,
            _ => x
        };
        var resolvedSource = MediaAssetHelper.ResolveAssetPath(block.ImageSource, _document?.DocumentPath);
        var (_, drawnH) = images.DrawAt(resolvedSource, new GpuRect(imgX, y, targetW, 360f));
        if (drawnH <= 0)
        {
            drawnH = 60f;
            var emptyRect = new GpuRect(imgX, y, targetW, drawnH);
            GpuDraw.FillRoundedRect(gpu, emptyRect, 6f, theme.CodeBackground);
            GpuDraw.DrawRoundedRect(gpu, emptyRect, 6f, theme.Border);
            if (_mediaPromptBlockId == block.Id)
            {
                var promptText = _mediaPromptInput.Length == 0 ? "Paste image URL (https://…) and press Enter…" : _mediaPromptInput;
                GpuDraw.DrawText(gpu, cache, promptText, new GpuRect(imgX + 14f, y + 20f, targetW - 28f, 20f),
                    _mediaPromptInput.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12f);
            }
            else if (images.IsRemotePending(resolvedSource))
            {
                GpuDraw.DrawText(gpu, cache, "Loading image from URL…", new GpuRect(imgX + 14f, y + 20f, targetW - 28f, 20f), theme.TextSecondary, 12f);
            }
            else
            {
                var hint = images.IsRemoteFailed(resolvedSource)
                    ? "Could not load image URL — click to choose file or paste another URL"
                    : "Click to choose image, or paste (Ctrl+V)…";
                GpuDraw.DrawText(gpu, cache, hint, new GpuRect(imgX + 14f, y + 20f, Math.Max(40f, targetW - 110f), 20f),
                    images.IsRemoteFailed(resolvedSource) ? theme.Accent : theme.TextSecondary, 12f);
                var urlBtnRect = new GpuRect(imgX + targetW - 88f, y + 16f, 76f, 28f);
                GpuDraw.FillInteractiveSurface(gpu, urlBtnRect, 4f, theme, false, urlBtnRect.Contains(_hoverX, _hoverY) ? 1f : 0f);
                GpuDraw.DrawText(gpu, cache, "Paste URL", new GpuRect(urlBtnRect.X + 10f, urlBtnRect.Y + 6f, 60f, 16f), theme.TextPrimary, 11f);
                _overlayTargets.Add((urlBtnRect, () => { _mediaPromptBlockId = block.Id; _mediaPromptInput = string.Empty; }));
                _overlayTargets.Add((new GpuRect(imgX, y, targetW - 92f, drawnH), () =>
                {
                    var picked = Win32.PickImageFile(Program.WindowHandle);
                    if (!string.IsNullOrEmpty(picked))
                    {
                        var rel = MediaAssetHelper.CopyToAssets(picked, _document?.DocumentPath) ?? picked;
                        _document?.SetImageSource(block.Id, rel);
                    }
                }));
            }
            return drawnH + 8f;
        }

        var imgRect = new GpuRect(imgX, y, targetW, drawnH);
        bool isHovered = imgRect.Contains(_hoverX, _hoverY) || _hoveredBlockId == block.Id || _resizingImageBlockId == block.Id;
        if (isHovered)
        {
            // Left & right drag-to-resize handles
            var leftHandle = new GpuRect(imgX + 4f, y + drawnH * 0.5f - 18f, 6f, 36f);
            var rightHandle = new GpuRect(imgX + targetW - 10f, y + drawnH * 0.5f - 18f, 6f, 36f);
            GpuDraw.FillRoundedRect(gpu, leftHandle, 3f, theme.Accent);
            GpuDraw.FillRoundedRect(gpu, rightHandle, 3f, theme.Accent);
            _imageResizeHandles.Add((new GpuRect(leftHandle.X - 4f, leftHandle.Y, 14f, leftHandle.Height), block.Id, -1, w, block.ImageWidthRatio));
            _imageResizeHandles.Add((new GpuRect(rightHandle.X - 4f, rightHandle.Y, 14f, rightHandle.Height), block.Id, 1, w, block.ImageWidthRatio));

            // Hover action bar (top-right)
            float barW = 196f;
            var barRect = new GpuRect(Math.Max(imgX + 6f, imgX + targetW - barW - 6f), y + 6f, barW, 26f);
            GpuDraw.FillNeumorphicRaised(gpu, barRect, 6f, theme, meshOpacity: 0.85f);
            var btns = new (string Label, Action OnClick)[]
            {
                ("L", () => _document?.SetBlockMetadata(block.Id, "align", "left")),
                ("C", () => _document?.SetBlockMetadata(block.Id, "align", "center")),
                ("R", () => _document?.SetBlockMetadata(block.Id, "align", "right")),
                ("⤢", () => _document?.SetImageWidthRatio(block.Id, block.ImageWidthRatio > 0.95 ? 0.6 : 1.0)),
                ("🔍", () => ImagePreviewRequested?.Invoke(resolvedSource)),
                ("↺", () =>
                {
                    var picked = Win32.PickImageFile(Program.WindowHandle);
                    if (!string.IsNullOrEmpty(picked))
                    {
                        var rel = MediaAssetHelper.CopyToAssets(picked, _document?.DocumentPath) ?? picked;
                        _document?.SetImageSource(block.Id, rel);
                    }
                }),
                ("×", () => _document?.DeleteBlock(block.Id)),
            };
            float bx = barRect.X + 4f;
            foreach (var (lbl, act) in btns)
            {
                var r = new GpuRect(bx, barRect.Y + 2f, 24f, 22f);
                GpuDraw.FillInteractiveSurface(gpu, r, 4f, theme, false, r.Contains(_hoverX, _hoverY) ? 1f : 0f);
                GpuDraw.DrawText(gpu, cache, lbl, new GpuRect(r.X + 6f, r.Y + 3f, 18f, 16f), theme.TextPrimary, 11f);
                _overlayTargets.Add((r, act));
                bx += 27f;
            }
        }

        // Caption below image
        float totalH = drawnH;
        bool isEditingCap = _editingCaptionBlockId == block.Id;
        string capText = isEditingCap ? _editingCaptionText : block.Text;
        if (!string.IsNullOrEmpty(capText) || isHovered || isEditingCap)
        {
            var capRect = new GpuRect(imgX, y + drawnH + 4f, targetW, 20f);
            string displayCap = string.IsNullOrEmpty(capText) ? "Add a caption…" : capText;
            GpuDraw.DrawText(gpu, cache, displayCap, capRect,
                string.IsNullOrEmpty(capText) ? theme.TextMuted : theme.TextSecondary, 11.5f);
            _overlayTargets.Add((capRect, () =>
            {
                _editingCaptionBlockId = block.Id;
                _editingCaptionText = block.Text;
                _editingCaptionCaret = block.Text.Length;
            }));
            totalH += 24f;
        }

        return totalH + 8f;
    }

    private static bool IsStructuralBlockType(string type) => type is
        "table" or "image" or "bookmark" or "file" or "audio" or "video" or "embed"
        or "tableOfContents" or "breadcrumb" or "pageLink" or "syncedBlock" or "columns" or "gridView" or "databaseView";

    private float RenderStructuralBlock(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache images,
        BlockViewModel block,
        float x,
        float y,
        float w,
        ThemePalette theme)
    {
        return block.Type switch
        {
            "table" => RenderTableBlock(gpu, cache, block, x, y, w, theme),
            "image" => RenderImageBlock(gpu, cache, images, block, x, y, w, theme),
            "tableOfContents" => RenderTableOfContentsBlock(gpu, cache, block, x, y, w, theme),
            "breadcrumb" => RenderBreadcrumbBlock(gpu, cache, x, y, w, theme),
            "pageLink" => RenderPageLinkBlock(gpu, cache, icons, block, x, y, w, theme),
            "syncedBlock" => RenderSyncedBlock(gpu, cache, icons, block, x, y, w, theme),
            "columns" => RenderColumnsBlock(gpu, cache, block, x, y, w, theme),
            "gridView" or "databaseView" => RenderGridViewBlock(gpu, cache, icons, block, x, y, w, theme),
            _ => RenderMediaCardBlock(gpu, cache, images, block, x, y, w, theme)
        };
    }

    private float RenderPageHeader(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache images,
        GpuRect bounds,
        float paperX,
        float paperWidth,
        float y,
        ThemePalette theme)
    {
        if (_document is null) return y;

        _coverHitRect = default;
        bool hasCover = !string.IsNullOrWhiteSpace(_document.CoverUrl);
        float targetCoverH = hasCover ? Math.Clamp(bounds.Width * (9f / 16f) * 0.40f, 186f, 340f) : 0f;
        float coverH = Program.Motion.Spring($"editor.{_instanceId}.coverH", targetCoverH, 210f, 24f);
        if (coverH > 1f)
        {
            var coverRect = new GpuRect(bounds.X + 1f, y - 20f, Math.Max(0f, bounds.Width - 2f), coverH);
            if (hasCover)
            {
                _coverHitRect = coverRect;
                var resolved = Templnote.Core.MediaAssetHelper.ResolveAssetPath(_document.CoverUrl, _document.DocumentPath);
                float effOffset = Math.Clamp(_document.CoverOffsetY + (_scrollY * 0.00025f), 0f, 1f);
                if (!images.DrawCover(resolved, coverRect, effOffset, opacity: 1f))
                {
                    var fallback = theme.IsDark ? GpuColor.FromHex(0x1E293B) : GpuColor.FromHex(0xCBD5E1);
                    GpuDraw.FillRect(gpu, coverRect, fallback);
                }

                bool coverHover = coverRect.Contains(_hoverX, _hoverY) || _draggingCover;
                float btnAlpha = Program.Motion.Damp($"editor.{_instanceId}.coverBtns", coverHover ? 1f : 0f, 16f);
                if (btnAlpha > 0.02f)
                {
                    float pillW = 92f;
                    float pillH = 26f;
                    var pillRect = new GpuRect(coverRect.X + coverRect.Width - pillW - 14f, coverRect.Y + 12f, pillW, pillH);
                    GpuDraw.PushOpacityLayer(gpu, pillRect, btnAlpha);
                    try
                    {
                        var pillBg = theme.IsDark ? new GpuColor(0.08f, 0.09f, 0.11f, 0.72f) : new GpuColor(0.96f, 0.97f, 0.99f, 0.82f);
                        GpuDraw.FillRoundedRect(gpu, pillRect, 7f, pillBg);
                        GpuDraw.DrawRoundedRect(gpu, pillRect, 7f, new GpuColor(1f, 1f, 1f, theme.IsDark ? 0.14f : 0.45f), 1f);

                        var changeRect = new GpuRect(pillRect.X + 2f, pillRect.Y + 2f, 60f, pillH - 4f);
                        if (changeRect.Contains(_hoverX, _hoverY))
                            GpuDraw.FillRoundedRect(gpu, changeRect, 5f, theme.HoverBackground);
                        GpuDraw.DrawText(gpu, cache, "Change", new GpuRect(changeRect.X + 9f, changeRect.Y + 3f, 48f, 16f), theme.TextPrimary, 11f);
                        _overlayTargets.Add((changeRect, () =>
                        {
                            var picked = Win32.PickImageFile(Program.WindowHandle);
                            if (!string.IsNullOrEmpty(picked))
                            {
                                var rel = Templnote.Core.MediaAssetHelper.CopyToAssets(picked, _document.DocumentPath);
                                if (!string.IsNullOrEmpty(rel)) _document.SetCover(rel);
                            }
                        }));

                        GpuDraw.FillRect(gpu, new GpuRect(pillRect.X + 63f, pillRect.Y + 5f, 1f, pillH - 10f), theme.Border);

                        var remRect = new GpuRect(pillRect.X + 65f, pillRect.Y + 2f, 25f, pillH - 4f);
                        if (remRect.Contains(_hoverX, _hoverY))
                            GpuDraw.FillRoundedRect(gpu, remRect, 5f, theme.HoverBackground);
                        icons.DrawIcon("ic_fluent_dismiss_16_regular.svg", remRect.X + 5f, remRect.Y + 4f, 14f, theme.TextSecondary);
                        _overlayTargets.Add((remRect, () => { _draggingCover = false; _document.SetCover(null); }));
                    }
                    finally
                    {
                        GpuDraw.PopLayer(gpu);
                    }
                }
            }
            y = coverRect.Y + coverRect.Height;
        }

        // Floating Page Icon (spring push-down) + Fixed-Gap Hover Action Row
        var headerX = paperX + 40f;
        var headerW = Math.Max(120f, paperWidth - 52f);
        bool hasIcon = !string.IsNullOrWhiteSpace(_document.PageIcon);
        float coverBottom = y;
        float iconAdvanceTarget = hasIcon ? (hasCover ? 40f : 76f) : (hasCover ? 10f : 0f);
        float iconAdvance = Program.Motion.Spring($"editor.{_instanceId}.iconH", iconAdvanceTarget, 220f, 24f);

        var activeTags = _document.GetPageTags();
        bool showTagsRow = activeTags.Count > 0 || _tagRemoving.Count > 0 || _document.IsPageLocked || _tagMenuOpen;

        float iconBottom = coverBottom + iconAdvance;
        if (hasIcon)
        {
            const float badgeSize = 72f;
            const float emojiSize = 64f;
            var iconBadge = new GpuRect(headerX, hasCover ? coverBottom - 36f : coverBottom, badgeSize, badgeSize);
            if (iconBadge.Contains(_hoverX, _hoverY) || _iconPickerOpen)
                GpuDraw.FillRoundedRect(gpu, iconBadge, 14f, theme.HoverBackground);

            var emojiRect = new GpuRect(iconBadge.X + (badgeSize - emojiSize) * 0.5f, iconBadge.Y + (badgeSize - emojiSize) * 0.5f, emojiSize, emojiSize);
            if (!images.Emojis.DrawEmoji(_document.PageIcon!, emojiRect))
                GpuDraw.DrawText(gpu, cache, _document.PageIcon!, new GpuRect(iconBadge.X + 8f, iconBadge.Y + 4f, 60f, 64f), theme.TextPrimary, 48f);
            _overlayTargets.Add((iconBadge, () =>
            {
                _iconPickerOpen = !_iconPickerOpen;
                _iconPickerAnchor = iconBadge;
            }));
            iconBottom = iconBadge.Y + iconBadge.Height;
        }
        y = coverBottom + iconAdvance;

        const float fixedActionGap = 26f;
        var headerZone = new GpuRect(headerX, y - (hasIcon ? 74f : 8f), headerW, fixedActionGap + (hasIcon ? 76f : 14f));
        bool headerHover = headerZone.Contains(_hoverX, _hoverY) || _iconPickerOpen;

        bool tagsBesideIcon = hasIcon && showTagsRow;
        float tagsStartX = tagsBesideIcon ? headerX + 84f : headerX;
        float tagsStartY = tagsBesideIcon ? (hasCover ? coverBottom + 8f : iconBottom - 24f) : y + fixedActionGap;

        float actionAlpha = Program.Motion.Damp($"editor.{_instanceId}.headerActions", headerHover ? 1f : 0f, 16f);
        if (actionAlpha > 0.02f)
        {
            float slideY = y - (1f - actionAlpha) * 4f;
            var actionRowRect = new GpuRect(headerX, slideY, headerW, 24f);
            GpuDraw.PushOpacityLayer(gpu, actionRowRect, actionAlpha);
            try
            {
                float ax = headerX;
                if (!hasIcon)
                {
                    var r = new GpuRect(ax, slideY, 74f, 22f);
                    if (r.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, r, 5f, theme.HoverBackground);
                    GpuDraw.DrawText(gpu, cache, "+ Add icon", new GpuRect(r.X + 6f, r.Y + 3f, 64f, 16f), theme.TextMuted, 11f);
                    _overlayTargets.Add((r, () =>
                    {
                        _iconPickerOpen = true;
                        _iconPickerAnchor = r;
                    }));
                    ax += 78f;
                }
                if (!hasCover)
                {
                    var r = new GpuRect(ax, slideY, 82f, 22f);
                    if (r.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, r, 5f, theme.HoverBackground);
                    GpuDraw.DrawText(gpu, cache, "+ Add cover", new GpuRect(r.X + 6f, r.Y + 3f, 72f, 16f), theme.TextMuted, 11f);
                    _overlayTargets.Add((r, () =>
                    {
                        var picked = Win32.PickImageFile(Program.WindowHandle);
                        if (!string.IsNullOrEmpty(picked))
                        {
                            var rel = Templnote.Core.MediaAssetHelper.CopyToAssets(picked, _document.DocumentPath);
                            if (!string.IsNullOrEmpty(rel)) _document.SetCover(rel);
                        }
                    }));
                    ax += 86f;
                }
                if (!showTagsRow)
                {
                    var tagBtn = new GpuRect(ax, slideY, 64f, 22f);
                    if (tagBtn.Contains(_hoverX, _hoverY)) GpuDraw.FillRoundedRect(gpu, tagBtn, 5f, theme.HoverBackground);
                    GpuDraw.DrawText(gpu, cache, "+ Tag", new GpuRect(tagBtn.X + 6f, tagBtn.Y + 3f, 54f, 16f), theme.TextMuted, 11f);
                    _overlayTargets.Add((tagBtn, () =>
                    {
                        _tagMenuOpen = true;
                        _tagMenuAnchor = tagBtn;
                        _tagFocusField = 0;
                        _tagNewInput = string.Empty;
                        _tagNewCaret = 0;
                        _tagSearchInput = string.Empty;
                        _tagSearchCaret = 0;
                        _tagScrollY = 0f;
                    }));
                }
            }
            finally
            {
                GpuDraw.PopLayer(gpu);
            }
        }
        y += fixedActionGap;

        // Inline Tags Row (aligned beside bottom-right of emoji when icon is present)
        if (showTagsRow)
        {
            var renderTags = new List<(string Tag, bool Removing)>(activeTags.Count + _tagRemoving.Count);
            foreach (var t in activeTags) renderTags.Add((t, false));
            foreach (var r in _tagRemoving)
                if (!activeTags.Any(a => string.Equals(a, r, StringComparison.OrdinalIgnoreCase)))
                    renderTags.Add((r, true));

            float labelW = 0f;
            float px = tagsStartX;
            float py = tagsStartY + 1f;
            float maxX = headerX + headerW;
            float rowStartY = tagsStartY;

            for (int i = 0; i < renderTags.Count; i++)
            {
                var (tag, removing) = renderTags[i];
                float anim = Program.Motion.Spring($"editor.{_instanceId}.tagAnim.{tag}", removing ? 0f : 1f, 250f, 24f);
                if (removing && anim <= 0.02f)
                {
                    _tagRemoving.Remove(tag);
                    continue;
                }
                anim = Math.Clamp(anim, 0.01f, 1f);

                var tagLayout = cache.GetOrCreateLayout(tag, _document.EffectiveFontFamily, 11.5f, 128f, bold: false, noWrap: true);
                float measuredW = DWriteCom.GetMetrics(tagLayout, out var tm) >= 0 ? tm.Width : tag.Length * 7f;
                float basePillW = Math.Clamp(measuredW + 18f, 36f, 140f);

                var roughRect = new GpuRect(px, py, basePillW + 16f, 22f);
                bool pillHover = !removing && roughRect.Contains(_hoverX, _hoverY);
                float disAlpha = Program.Motion.Damp($"editor.{_instanceId}.tagDis.{tag}", pillHover ? 1f : 0f, 18f);

                float fullPillW = Math.Min(156f, basePillW + disAlpha * 16f) * anim;
                if (px + fullPillW > maxX && px > tagsStartX + labelW)
                {
                    px = tagsStartX + labelW;
                    py += 26f;
                }

                var pillRect = new GpuRect(px, py, fullPillW, 22f);
                var pillBg = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, (theme.IsDark ? 0.34f : 0.20f) * anim);
                var pillBorder = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, (theme.IsDark ? 0.55f : 0.40f) * anim);
                GpuDraw.FillRoundedRect(gpu, pillRect, 6f, pillBg);
                GpuDraw.DrawRoundedRect(gpu, pillRect, 6f, pillBorder, 1f);

                float textAvailW = Math.Max(8f, fullPillW - 14f - disAlpha * 15f);
                if (textAvailW > 10f)
                {
                    GpuDraw.PushClip(gpu, new GpuRect(pillRect.X + 7f, pillRect.Y, textAvailW, pillRect.Height));
                    GpuDraw.DrawTextFadeRight(gpu, cache, tag,
                        new GpuRect(pillRect.X + 7f, pillRect.Y + 3f, textAvailW, 16f),
                        theme.TextPrimary with { A = anim }, 11.5f);
                    GpuDraw.PopClip(gpu);
                }

                if (disAlpha > 0.05f && !removing)
                {
                    var disRect = new GpuRect(pillRect.X + fullPillW - 17f, pillRect.Y + 3f, 14f, 16f);
                    icons.DrawIcon("ic_fluent_dismiss_16_regular.svg", disRect.X, disRect.Y + 2f, 12f, theme.TextPrimary with { A = disAlpha });
                    var tagCopy = tag;
                    _overlayTargets.Add((disRect, () =>
                    {
                        _tagRemoving.Add(tagCopy);
                        _document.RemoveTag(tagCopy);
                    }));
                }
                else if (!removing)
                {
                    _overlayTargets.Add((pillRect, () =>
                    {
                        _tagMenuOpen = true;
                        _tagMenuAnchor = pillRect;
                        _tagFocusField = 0;
                    }));
                }

                px += fullPillW + 6f;
            }

            // Compact "+ Add" button on the right side of the tags
            if (px + 24f > maxX && px > tagsStartX + labelW)
            {
                px = tagsStartX + labelW;
                py += 26f;
            }
            var inlineAddBtn = new GpuRect(px, py, 22f, 22f);
            bool addHover = inlineAddBtn.Contains(_hoverX, _hoverY);
            GpuDraw.FillRoundedRect(gpu, inlineAddBtn, 6f, addHover ? theme.HoverBackground : theme.CodeBackground);
            GpuDraw.DrawText(gpu, cache, "+", new GpuRect(inlineAddBtn.X + 6f, inlineAddBtn.Y + 2f, 12f, 18f),
                addHover ? theme.TextPrimary : theme.TextMuted, 13f);
            _overlayTargets.Add((inlineAddBtn, () =>
            {
                _tagMenuOpen = !_tagMenuOpen;
                _tagMenuAnchor = inlineAddBtn;
                _tagFocusField = 0;
                _tagNewInput = string.Empty;
                _tagNewCaret = 0;
                _tagSearchInput = string.Empty;
                _tagSearchCaret = 0;
                _tagScrollY = 0f;
            }));
            px += 28f;

            if (_document.IsPageLocked)
            {
                var (words, mins) = _document.GetWordCountAndReadingTime();
                var lockNote = $"🔒 Locked • {words}w";
                if (px + 96f <= maxX)
                    GpuDraw.DrawText(gpu, cache, lockNote, new GpuRect(maxX - 96f, rowStartY + 4f, 96f, 16f), theme.Accent, 10.5f);
            }

            float extraWrappedH = Math.Max(0f, py - rowStartY);
            if (tagsBesideIcon)
            {
                float targetExtra = extraWrappedH > 1f ? extraWrappedH + 4f : 0f;
                float animExtra = Program.Motion.Spring($"editor.{_instanceId}.tagsRowH", targetExtra, 240f, 26f);
                y += animExtra;
            }
            else
            {
                float targetTagsH = extraWrappedH + 28f;
                float animTagsH = Program.Motion.Spring($"editor.{_instanceId}.tagsRowH", targetTagsH, 240f, 26f);
                y += animTagsH;
            }
        }

        y = RenderGridRowPropertiesHeader(gpu, cache, icons, paperX, y, paperWidth, theme);

        return y;
    }

    private float RenderTableOfContentsBlock(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        var blocks = _document?.Blocks;
        int headingCount = 0;
        if (blocks is not null)
        {
            for (int i = 0; i < blocks.Count; i++)
                if (blocks[i].Type == "heading" && !string.IsNullOrWhiteSpace(blocks[i].Text))
                    headingCount++;
        }

        float rowH = 22f;
        float headerH = 24f;
        float cardH = headerH + Math.Max(1, headingCount) * rowH + 10f;
        var cardRect = new GpuRect(x, y, w, cardH);

        GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.CodeBackground);
        GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, theme.Border);
        GpuDraw.DrawText(gpu, cache, "TABLE OF CONTENTS", new GpuRect(x + 12f, y + 6f, w - 24f, 16f), theme.TextMuted, 10f, bold: true);

        if (headingCount == 0 || blocks is null)
        {
            GpuDraw.DrawText(gpu, cache, "Add headings (H1–H6) to build a live outline", new GpuRect(x + 12f, y + headerH + 2f, w - 24f, 18f), theme.TextMuted, 11.5f);
            return cardH + 6f;
        }

        float ry = y + headerH + 2f;
        for (int i = 0; i < blocks.Count; i++)
        {
            var h = blocks[i];
            if (h.Type != "heading" || string.IsNullOrWhiteSpace(h.Text)) continue;
            int indentLevel = Math.Clamp(h.HeadingLevel - 1, 0, 4);
            float hx = x + 12f + indentLevel * 14f;
            var itemRect = new GpuRect(x + 6f, ry, w - 12f, rowH - 2f);
            if (itemRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, itemRect, 5f, theme.HoverBackground);

            GpuDraw.DrawText(gpu, cache, h.DisplayText, new GpuRect(hx, ry + 2f, Math.Max(40f, x + w - hx - 12f), 17f),
                h.HeadingLevel == 1 ? theme.TextPrimary : theme.TextSecondary, h.HeadingLevel == 1 ? 12.5f : 11.5f, bold: h.HeadingLevel == 1);

            var targetId = h.Id;
            _overlayTargets.Add((itemRect, () =>
            {
                _focusedBlockId = targetId;
                _caretIndex = _selectionAnchor = 0;
                _jumpHighlightBlockId = targetId;
                _jumpHighlightAlpha = 1f;
                _scrollToFocusedBlock = true;
            }));
            ry += rowH;
        }

        return cardH + 6f;
    }

    private float RenderBreadcrumbBlock(GpuDevice gpu, TextLayoutCache cache, float x, float y, float w, ThemePalette theme)
    {
        var rel = _document?.CurrentRelativePath ?? "Untitled";
        var parts = rel.Split('/', StringSplitOptions.RemoveEmptyEntries);
        var segments = new List<(string Label, string? FolderPath)> { ("Documents", null) };
        string acc = string.Empty;
        for (int i = 0; i < parts.Length; i++)
        {
            acc = string.IsNullOrEmpty(acc) ? parts[i] : acc + "/" + parts[i];
            bool isLast = i == parts.Length - 1;
            segments.Add((parts[i], isLast ? null : acc));
        }

        float bx = x;
        float by = y + 2f;
        for (int i = 0; i < segments.Count; i++)
        {
            var (label, folderRel) = segments[i];
            float pillW = Math.Clamp(label.Length * 7.2f + 16f, 36f, 180f);
            if (bx + pillW > x + w) break;

            var pillRect = new GpuRect(bx, by, pillW, 22f);
            bool isCurrent = i == segments.Count - 1;
            if (!isCurrent && pillRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, pillRect, 5f, theme.HoverBackground);
            else if (isCurrent)
                GpuDraw.FillRoundedRect(gpu, pillRect, 5f, theme.CodeBackground);

            GpuDraw.DrawText(gpu, cache, label, new GpuRect(pillRect.X + 8f, pillRect.Y + 3f, pillW - 14f, 16f),
                isCurrent ? theme.TextPrimary : theme.TextSecondary, 11.5f, bold: isCurrent);

            if (!isCurrent)
            {
                var targetFolder = folderRel;
                _overlayTargets.Add((pillRect, () => BreadcrumbNavigateRequested?.Invoke(targetFolder)));
            }
            bx += pillW + 2f;
            if (i < segments.Count - 1 && bx + 14f <= x + w)
            {
                GpuDraw.DrawText(gpu, cache, "›", new GpuRect(bx + 2f, by + 2f, 12f, 16f), theme.TextMuted, 12f);
                bx += 14f;
            }
        }
        return 30f;
    }

    private float RenderPageLinkBlock(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        float cardH = 54f;
        var cardRect = new GpuRect(x, y, w, cardH);
        bool hovered = cardRect.Contains(_hoverX, _hoverY);

        if (string.IsNullOrWhiteSpace(block.PageLinkPath))
        {
            GpuDraw.FillElevatedCard(gpu, cardRect, 8f, theme, hovered ? 0.9f : 0.45f);
            icons.DrawIcon("ic_fluent_document_add_16_regular.svg", x + 14f, y + 17f, 18f, theme.Accent);
            GpuDraw.DrawText(gpu, cache, "Create a new sub-page…", new GpuRect(x + 40f, y + 17f, w - 60f, 20f), theme.TextSecondary, 13f);
            _overlayTargets.Add((cardRect, () =>
            {
                var created = _document?.CreateAndLinkSubpage(block.Id);
                if (created is not null)
                    SubpageOpenRequested?.Invoke(created.FullPath);
            }));
            return cardH + 6f;
        }

        var summary = GetCachedSubpageSummary(block.PageLinkPath);
        string title = summary?.Title ?? (string.IsNullOrWhiteSpace(block.MediaTitle) ? Path.GetFileNameWithoutExtension(block.PageLinkPath) : block.MediaTitle);
        string? icon = summary?.Icon;

        bool isGridLink = !string.IsNullOrEmpty(block.GridId)
            || string.Equals(Path.GetFileName(block.PageLinkPath), GridService.GridPageFileName, StringComparison.OrdinalIgnoreCase)
            || string.Equals(Path.GetFileName(block.PageLinkPath), GridService.LegacyPageFileName, StringComparison.OrdinalIgnoreCase);
        if (isGridLink)
        {
            var gridRec = !string.IsNullOrEmpty(block.GridId)
                ? Program.ViewModel.Grids.GetGrid(block.GridId)
                : null;
            var gridTitle = gridRec?.Schema.Title ?? title;
            var resolvedFull = (gridRec is not null ? GridService.ResolveGridPagePath(gridRec.FolderPath) : null)
                ?? (summary?.FullPath ?? Path.Combine(Templnote.Engine.AppPaths.DocumentsDirectory(), block.PageLinkPath));

            float rowH = 30f;
            var rowRect = new GpuRect(x, y, w, rowH);
            if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 5f, theme.HoverBackground);

            if (!string.IsNullOrWhiteSpace(icon))
                GpuDraw.DrawText(gpu, cache, icon!, new GpuRect(x + 6f, y + 5f, 20f, 20f), theme.TextPrimary, 15f);
            else
                icons.DrawIcon(GridFluentIcon, x + 8f, y + 7f, 16f, theme.TextSecondary);

            GpuDraw.DrawText(gpu, cache, gridTitle, new GpuRect(x + 30f, y + 6f, w - 40f, 18f), theme.TextPrimary, 13.5f, bold: true);
            _overlayTargets.Add((rowRect, () => SubpageOpenRequested?.Invoke(resolvedFull)));
            return rowH + 4f;
        }

        GpuDraw.FillElevatedCard(gpu, cardRect, 8f, theme, hovered ? 0.9f : 0.45f);
        string snippet = string.IsNullOrWhiteSpace(summary?.Snippet) ? block.PageLinkPath : summary!.Snippet;

        if (!string.IsNullOrWhiteSpace(icon))
            GpuDraw.DrawText(gpu, cache, icon!, new GpuRect(x + 12f, y + 13f, 26f, 26f), theme.TextPrimary, 18f);
        else
            icons.DrawIcon("ic_fluent_document_16_regular.svg", x + 14f, y + 17f, 18f, theme.Accent);

        GpuDraw.DrawText(gpu, cache, title, new GpuRect(x + 42f, y + 9f, w - 110f, 18f), theme.TextPrimary, 13f, bold: true);
        GpuDraw.DrawText(gpu, cache, snippet, new GpuRect(x + 42f, y + 29f, w - 110f, 16f), theme.TextMuted, 11f);
        if (hovered)
            GpuDraw.DrawText(gpu, cache, "Open ↗", new GpuRect(x + w - 62f, y + 18f, 52f, 18f), theme.Accent, 11.5f, bold: true);

        _overlayTargets.Add((cardRect, () =>
        {
            var full = summary?.FullPath ?? Path.Combine(Templnote.Engine.AppPaths.DocumentsDirectory(), block.PageLinkPath);
            SubpageOpenRequested?.Invoke(full);
        }));
        return cardH + 6f;
    }

    private Templnote.Core.SubpageInfo? GetCachedSubpageSummary(string pagePath)
    {
        var root = Templnote.Engine.AppPaths.DocumentsDirectory();
        var full = Path.IsPathRooted(pagePath) ? pagePath : Path.GetFullPath(Path.Combine(root, pagePath));
        DateTime mtime = File.Exists(full) ? File.GetLastWriteTimeUtc(full) : DateTime.MinValue;
        if (_subpageSummaryCache.TryGetValue(full, out var cached) && cached.UtcWrite == mtime)
            return cached.Info;
        if (_subpageSummaryCache.Count > 64)
            _subpageSummaryCache.Clear();
        var info = Templnote.Core.SubpageHelper.ReadSummary(full);
        _subpageSummaryCache[full] = (mtime, info);
        return info;
    }

    private float RenderSyncedBlock(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        var root = Templnote.Engine.AppPaths.DocumentsDirectory();
        var entry = string.IsNullOrWhiteSpace(block.SyncId) ? null : Templnote.Core.SyncedBlockStore.Get(root, block.SyncId);
        string content = _editingSyncedBlockId == block.Id
            ? _editingSyncedText
            : (entry is not null && !string.IsNullOrEmpty(entry.Content) ? entry.Content : block.Text);
        if (string.IsNullOrWhiteSpace(content)) content = "Click to edit synced content…";

        float textH = Math.Max(22f, EstimateBlockHeight(content, w - 24f, 13.5f * ComputeEditorScaleFactor()));
        float cardH = 26f + textH + 10f;
        var cardRect = new GpuRect(x, y, w, cardH);
        bool hovered = cardRect.Contains(_hoverX, _hoverY) || _editingSyncedBlockId == block.Id;

        GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.CodeBackground);
        var borderCol = hovered ? theme.Accent : new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.45f);
        GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, borderCol, hovered ? 1.5f : 1f);

        int pageCount = entry?.Pages.Count ?? 1;
        string badge = string.IsNullOrWhiteSpace(block.SyncId)
            ? "⟳ Synced block (click to initialize)"
            : $"⟳ Synced across {pageCount} {(pageCount == 1 ? "page" : "pages")}";
        GpuDraw.DrawText(gpu, cache, badge, new GpuRect(x + 12f, y + 6f, w - 24f, 16f), theme.Accent, 10.5f, bold: true);

        bool isEmpty = string.IsNullOrWhiteSpace(entry?.Content) && string.IsNullOrWhiteSpace(block.Text) && _editingSyncedBlockId != block.Id;
        GpuDraw.DrawText(gpu, cache, content, new GpuRect(x + 12f, y + 24f, w - 24f, textH),
            isEmpty ? theme.TextMuted : theme.TextPrimary, 13.5f);

        _overlayTargets.Add((cardRect, () =>
        {
            _editingSyncedBlockId = block.Id;
            _editingSyncedText = entry?.Content ?? block.Text;
        }));
        return cardH + 6f;
    }

    private float RenderColumnsBlock(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        int cols = Math.Clamp(block.ColumnCount <= 0 ? 2 : block.ColumnCount, 2, 4);
        var ratios = GetColumnRatios(block, cols);
        float cardH = 68f;
        float gap = 10f;
        float usableW = Math.Max(40f, w - gap * (cols - 1));
        float cx = x;

        for (int c = 0; c < cols; c++)
        {
            float cw = usableW * ratios[c];
            var colRect = new GpuRect(cx, y, cw, cardH);
            GpuDraw.FillRoundedRect(gpu, colRect, 8f, theme.CodeBackground);
            GpuDraw.DrawRoundedRect(gpu, colRect, 8f, theme.Border);
            int pct = (int)MathF.Round(ratios[c] * 100f);
            GpuDraw.DrawText(gpu, cache, $"Column {c + 1}  ({pct}%)", new GpuRect(cx + 10f, y + 10f, cw - 20f, 18f), theme.TextSecondary, 11.5f, bold: true);
            GpuDraw.DrawText(gpu, cache, "Drag divider to resize", new GpuRect(cx + 10f, y + 32f, cw - 20f, 16f), theme.TextMuted, 10.5f);

            if (c < cols - 1)
            {
                var divRect = new GpuRect(cx + cw + 1f, y + 6f, gap - 2f, cardH - 12f);
                bool divHover = divRect.Contains(_hoverX, _hoverY) || (_resizingColumnsBlockId == block.Id && _resizingColumnsDividerIdx == c);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(divRect.X + 3f, divRect.Y, 2f, divRect.Height), 1f,
                    divHover ? theme.Accent : theme.Border);
                _columnResizeHandles.Add((divRect, block.Id, c, usableW, ratios));
            }
            cx += cw + gap;
        }
        return cardH + 6f;
    }

    private float[] GetColumnRatios(BlockViewModel block, int cols)
    {
        if (_resizingColumnsBlockId == block.Id && _columnRatiosCache.TryGetValue(block.Id, out var live) && live.Length == cols)
            return live;

        var result = new float[cols];
        bool parsed = false;
        if (!string.IsNullOrWhiteSpace(block.ColumnRatios))
        {
            var parts = block.ColumnRatios.Split(',', StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length == cols)
            {
                float sum = 0f;
                parsed = true;
                for (int i = 0; i < cols; i++)
                {
                    if (float.TryParse(parts[i], System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var v) && v > 0.05f)
                    {
                        result[i] = v;
                        sum += v;
                    }
                    else { parsed = false; break; }
                }
                if (parsed && sum > 0.1f)
                    for (int i = 0; i < cols; i++) result[i] /= sum;
            }
        }
        if (!parsed)
        {
            float eq = 1f / cols;
            for (int i = 0; i < cols; i++) result[i] = eq;
        }
        _columnRatiosCache[block.Id] = result;
        return result;
    }

    private static readonly string[] EmojiCategoryIcons =
    [
        "✨", "😀", "👋", "🌿", "🍕", "✈️", "⚽", "💡", "💜", "🏁"
    ];

    private void EnsureEmojiFilter()
    {
        if (_emojiFilterCat == _emojiCategoryIndex && string.Equals(_emojiFilterQuery, _emojiSearchInput, StringComparison.Ordinal))
            return;

        _emojiFilterCat = _emojiCategoryIndex;
        _emojiFilterQuery = _emojiSearchInput;
        var cat = (_emojiCategoryIndex >= 0 && _emojiCategoryIndex < FluentEmojiCatalog.Categories.Length)
            ? FluentEmojiCatalog.Categories[_emojiCategoryIndex]
            : "All";
        FluentEmojiCatalog.Filter(_emojiSearchInput, cat, _emojiFiltered);
        _emojiSelectedIndex = Math.Clamp(_emojiSelectedIndex, 0, Math.Max(0, _emojiFiltered.Count - 1));
    }

    private void EnsureEmojiSelectionVisible()
    {
        const int cols = 8;
        const float cellSize = 38f;
        const float gridHeight = 230f; // popH (342) - 112
        int row = _emojiSelectedIndex / cols;
        float rowTop = row * cellSize;
        float rowBottom = rowTop + cellSize;
        if (rowTop < _emojiScrollY)
            _emojiScrollY = rowTop;
        else if (rowBottom > _emojiScrollY + gridHeight)
            _emojiScrollY = Math.Min(_emojiMaxScrollY, rowBottom - gridHeight);
    }

    private void RenderIconPickerPopover(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        WallpaperCache images,
        GpuRect bounds,
        ThemePalette theme,
        float visibility)
    {
        EnsureEmojiFilter();

        const float popW = 336f;
        const float popH = 342f;
        const float cornerRadius = 12f;
        float px = Math.Clamp(_iconPickerAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
        float targetPy = Math.Clamp(_iconPickerAnchor.Y + _iconPickerAnchor.Height + 6f,
            bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
        float py = Program.Motion.Spring($"editor.{_instanceId}.iconPickerY", targetPy, 340f, 22f) + (1f - visibility) * 8f;
        var popRect = new GpuRect(px, py, popW, popH);

        RenderAnimatedPopoverShell(gpu, popRect, cornerRadius, visibility, theme, () =>
        {
            if (_iconPickerOpen)
                _overlayTargets.Add((popRect, () => { }));

            // Top Search Bar + Random + Clear
            var searchRect = new GpuRect(px + 10f, py + 10f, popW - 76f, 28f);
            GpuDraw.FillRoundedRect(gpu, searchRect, 7f, theme.HoverBackground);
            GpuDraw.DrawRoundedRect(gpu, searchRect, 7f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.50f), 1f);
            icons.DrawIcon("ic_fluent_search_16_regular.svg", searchRect.X + 8f, searchRect.Y + 6f, 15f, theme.TextMuted);

            var searchTextRect = new GpuRect(searchRect.X + 27f, searchRect.Y + 6f, searchRect.Width - 35f, 18f);
            if (_emojiSearchInput.Length > 0)
                GpuDraw.DrawTextFadeRight(gpu, cache, _emojiSearchInput, searchTextRect, theme.TextPrimary, 12f);
            else
                GpuDraw.DrawText(gpu, cache, "Search Fluent emojis...", searchTextRect, theme.TextMuted, 12f);

            if (_iconPickerOpen)
            {
                float cx = MeasureCaretOffset(cache, _emojiSearchInput, _emojiSearchCaret, _document?.EffectiveFontFamily ?? "Segoe UI", 12f, searchTextRect.Width);
                float caretX = Math.Min(searchTextRect.X + searchTextRect.Width - 2f, searchTextRect.X + cx);
                GpuDraw.FillRect(gpu, new GpuRect(caretX, searchRect.Y + 6f, 1.5f, 16f), theme.Accent);
            }

            // Random emoji button
            var randRect = new GpuRect(searchRect.X + searchRect.Width + 6f, py + 10f, 28f, 28f);
            float randHover = Program.Motion.Damp($"editor.{_instanceId}.emojiRand", randRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 16f);
            GpuDraw.FillInteractiveSurface(gpu, randRect, 7f, theme, false, randHover);
            images.Emojis.DrawEmoji("🎲", new GpuRect(randRect.X + 5f, randRect.Y + 5f, 18f, 18f));
            if (_iconPickerOpen)
            {
                _overlayTargets.Add((randRect, () =>
                {
                    if (_emojiFiltered.Count > 0)
                    {
                        var pick = _emojiFiltered[Random.Shared.Next(_emojiFiltered.Count)];
                        _document?.SetPageIcon(pick.Glyph);
                        _iconPickerOpen = false;
                    }
                }));
            }

            // Clear / Remove icon button
            var clearTopRect = new GpuRect(randRect.X + 32f, py + 10f, 28f, 28f);
            float clearHover = Program.Motion.Damp($"editor.{_instanceId}.emojiClear", clearTopRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 16f);
            GpuDraw.FillInteractiveSurface(gpu, clearTopRect, 7f, theme, false, clearHover);
            icons.DrawIcon("ic_fluent_dismiss_16_regular.svg", clearTopRect.X + 7f, clearTopRect.Y + 7f, 14f, theme.TextMuted);
            if (_iconPickerOpen)
                _overlayTargets.Add((clearTopRect, () => { _document?.SetPageIcon(null); _iconPickerOpen = false; }));

            // Category Tabs Strip with animated sliding pill & accent bar
            float catY = py + 44f;
            float catW = (popW - 20f) / FluentEmojiCatalog.Categories.Length;
            float targetCatX = px + 10f + _emojiCategoryIndex * catW;
            float animCatX = Program.Motion.Damp($"editor.{_instanceId}.emojiCatX", targetCatX, 20f);
            var activeCatPill = new GpuRect(animCatX, catY, catW - 2f, 26f);
            GpuDraw.FillRoundedRect(gpu, activeCatPill, 6f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f));
            GpuDraw.FillRoundedRect(gpu, new GpuRect(activeCatPill.X + 6f, activeCatPill.Y + activeCatPill.Height - 2f, activeCatPill.Width - 12f, 2f), 1f, theme.Accent);

            for (int c = 0; c < FluentEmojiCatalog.Categories.Length; c++)
            {
                var catRect = new GpuRect(px + 10f + c * catW, catY, catW - 2f, 26f);
                bool activeCat = c == _emojiCategoryIndex;
                float catHover = Program.Motion.Damp($"editor.{_instanceId}.emojiCatH.{c}", !activeCat && catRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 16f);
                if (catHover > 0.01f)
                    GpuDraw.FillRoundedRect(gpu, catRect, 6f, new GpuColor(theme.HoverBackground.R, theme.HoverBackground.G, theme.HoverBackground.B, theme.HoverBackground.A * catHover));

                var cGlyph = c < EmojiCategoryIcons.Length ? EmojiCategoryIcons[c] : "✨";
                float iconSize = 17f;
                var iconRect = new GpuRect(catRect.X + (catRect.Width - iconSize) * 0.5f, catRect.Y + 4f, iconSize, iconSize);
                if (!images.Emojis.DrawEmoji(cGlyph, iconRect))
                    GpuDraw.DrawText(gpu, cache, cGlyph, iconRect, theme.TextPrimary, 13f);

                if (_iconPickerOpen)
                {
                    int capturedCat = c;
                    _overlayTargets.Add((catRect, () =>
                    {
                        _emojiCategoryIndex = capturedCat;
                        _emojiScrollY = 0f;
                        _emojiSelectedIndex = 0;
                    }));
                }
            }

            // Divider
            GpuDraw.FillRect(gpu, new GpuRect(px + 10f, catY + 30f, popW - 20f, 1f), theme.Border);

            // Virtualized 8-column Emoji Grid
            const int cols = 8;
            const float cellSize = 38f;
            const float gridPadX = 14f;
            var gridRect = new GpuRect(px + 6f, catY + 35f, popW - 12f, popH - 112f);
            int totalRows = (_emojiFiltered.Count + cols - 1) / cols;
            float contentH = totalRows * cellSize;
            _emojiMaxScrollY = Math.Max(0f, contentH - gridRect.Height);
            _emojiScrollY = Math.Clamp(_emojiScrollY, 0f, _emojiMaxScrollY);

            string footerLabel = FluentEmojiCatalog.Categories[Math.Clamp(_emojiCategoryIndex, 0, FluentEmojiCatalog.Categories.Length - 1)];

            GpuDraw.PushClip(gpu, gridRect);
            try
            {
                if (_emojiFiltered.Count == 0)
                {
                    GpuDraw.DrawText(gpu, cache, "No matching emojis", new GpuRect(gridRect.X + 16f, gridRect.Y + 24f, gridRect.Width - 32f, 20f), theme.TextMuted, 12f);
                }
                else
                {
                    int firstRow = Math.Max(0, (int)Math.Floor(_emojiScrollY / cellSize));
                    int lastRow = Math.Min(totalRows - 1, (int)Math.Ceiling((_emojiScrollY + gridRect.Height) / cellSize));

                    for (int row = firstRow; row <= lastRow; row++)
                    {
                        float cy = gridRect.Y + row * cellSize - _emojiScrollY;
                        for (int col = 0; col < cols; col++)
                        {
                            int idx = row * cols + col;
                            if (idx >= _emojiFiltered.Count) break;

                            var item = _emojiFiltered[idx];
                            var cellRect = new GpuRect(px + gridPadX + col * cellSize, cy, cellSize - 2f, cellSize - 2f);
                            bool isHovered = gridRect.Contains(_hoverX, _hoverY) && cellRect.Contains(_hoverX, _hoverY);
                            bool isSelected = idx == _emojiSelectedIndex || string.Equals(_document?.PageIcon, item.Glyph, StringComparison.Ordinal);

                            GpuDraw.FillInteractiveSurface(gpu, cellRect, 8f, theme, isSelected, isHovered ? 1f : 0f);
                            if (isSelected)
                                GpuDraw.DrawRoundedRect(gpu, cellRect, 8f, theme.Accent, 1f);

                            if (isHovered)
                                footerLabel = item.Name;

                            var imgRect = new GpuRect(cellRect.X + 5f, cellRect.Y + 5f, cellRect.Width - 10f, cellRect.Height - 10f);
                            if (!images.Emojis.DrawEmoji(item.Glyph, imgRect))
                                GpuDraw.DrawText(gpu, cache, item.Glyph, imgRect, theme.TextPrimary, 18f);

                            if (_iconPickerOpen && cellRect.Y + cellRect.Height > gridRect.Y && cellRect.Y < gridRect.Y + gridRect.Height)
                            {
                                var capturedGlyph = item.Glyph;
                                _overlayTargets.Add((cellRect, () =>
                                {
                                    _document?.SetPageIcon(capturedGlyph);
                                    _iconPickerOpen = false;
                                }));
                            }
                        }
                    }
                }
            }
            finally
            {
                GpuDraw.PopClip(gpu);
            }

            // Subtle Grid Scrollbar
            if (_emojiMaxScrollY > 1f)
            {
                float trackH = gridRect.Height - 8f;
                float thumbH = Math.Max(22f, trackH * (gridRect.Height / contentH));
                float thumbY = gridRect.Y + 4f + (trackH - thumbH) * (_emojiScrollY / _emojiMaxScrollY);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(px + popW - 7f, thumbY, 3f, thumbH), 1.5f, new GpuColor(theme.TextMuted.R, theme.TextMuted.G, theme.TextMuted.B, 0.35f));
            }

            // Bottom Status Bar (emoji name + count)
            float footerY = py + popH - 28f;
            GpuDraw.FillRect(gpu, new GpuRect(px + 10f, footerY - 3f, popW - 20f, 1f), theme.Border);
            GpuDraw.DrawTextFadeRight(gpu, cache, footerLabel, new GpuRect(px + 12f, footerY + 3f, popW - 86f, 18f), theme.TextMuted, 11f);
            string countStr = $"{_emojiFiltered.Count}";
            float countW = MeasureCaretOffset(cache, countStr, countStr.Length, _document?.EffectiveFontFamily ?? "Segoe UI", 11f, 80f);
            GpuDraw.DrawText(gpu, cache, countStr, new GpuRect(px + popW - 12f - countW, footerY + 3f, countW + 4f, 18f), theme.TextMuted, 11f);
        });
    }

    private static unsafe void RenderAnimatedPopoverShell(
        GpuDevice gpu,
        GpuRect popRect,
        float cornerRadius,
        float visibility,
        ThemePalette theme,
        Action drawContent)
    {
        var layerRect = new GpuRect(popRect.X - 16f, popRect.Y - 16f, popRect.Width + 32f, popRect.Height + 32f);
        float scale = 0.96f + 0.04f * visibility;
        float pivotX = popRect.X + popRect.Width * 0.5f;
        float pivotY = popRect.Y;

        GpuDraw.PushOpacityLayer(gpu, layerRect, visibility);
        try
        {
            Silk.NET.Maths.Matrix3X2<float> prevXform = default;
            gpu.Context->GetTransform(&prevXform);
            var scaleSys = System.Numerics.Matrix3x2.CreateScale(scale, scale, new System.Numerics.Vector2(pivotX, pivotY));
            var prevSys = new System.Numerics.Matrix3x2(prevXform.M11, prevXform.M12, prevXform.M21, prevXform.M22, prevXform.M31, prevXform.M32);
            var combSys = scaleSys * prevSys;
            var comb = new Silk.NET.Maths.Matrix3X2<float>(combSys.M11, combSys.M12, combSys.M21, combSys.M22, combSys.M31, combSys.M32);
            gpu.Context->SetTransform(&comb);
            try
            {
                GpuDraw.FillNeumorphicRaised(gpu, popRect, cornerRadius, theme, meshOpacity: 0.85f);
                GpuDraw.DrawRoundedRect(gpu, popRect, cornerRadius, theme.Border, 1f);
                drawContent();
            }
            finally
            {
                gpu.Context->SetTransform(&prevXform);
            }
        }
        finally
        {
            GpuDraw.PopLayer(gpu);
        }
    }

    private void RenderTagMenuPopover(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, GpuRect bounds, ThemePalette theme, float visibility)
    {
        if (_document is null) return;
        const float popW = 268f;
        const float popH = 224f;
        const float cornerRadius = 12f;
        float px = Math.Clamp(_tagMenuAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
        float targetPy = Math.Clamp(_tagMenuAnchor.Y + _tagMenuAnchor.Height + 6f,
            bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
        float py = Program.Motion.Spring($"editor.{_instanceId}.tagMenuY", targetPy, 340f, 22f) + (1f - visibility) * 8f;
        var popRect = new GpuRect(px, py, popW, popH);

        RenderAnimatedPopoverShell(gpu, popRect, cornerRadius, visibility, theme, () =>
        {

            // Row 1: + New Tag input
            var newRow = new GpuRect(px + 8f, py + 8f, popW - 16f, 28f);
            bool newFocus = _tagFocusField == 0;
            if (newFocus || newRow.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, newRow, 6f, theme.HoverBackground);
            if (newFocus)
                GpuDraw.DrawRoundedRect(gpu, newRow, 6f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.55f), 1f);

            GpuDraw.DrawText(gpu, cache, "+", new GpuRect(newRow.X + 9f, newRow.Y + 5f, 14f, 18f), theme.TextMuted, 14f);
            var newTextRect = new GpuRect(newRow.X + 26f, newRow.Y + 6f, newRow.Width - 34f, 18f);
            if (_tagNewInput.Length > 0)
            {
                GpuDraw.DrawTextFadeRight(gpu, cache, _tagNewInput, newTextRect, theme.TextPrimary, 12f);
            }
            else
            {
                GpuDraw.DrawText(gpu, cache, "New Tag", newTextRect, theme.TextMuted, 12f, bold: true);
            }
            if (newFocus)
            {
                float cx = MeasureCaretOffset(cache, _tagNewInput, _tagNewCaret, _document.EffectiveFontFamily, 12f, newTextRect.Width);
                GpuDraw.FillRect(gpu, new GpuRect(newTextRect.X + Math.Min(cx, newTextRect.Width - 2f), newTextRect.Y + 1f, 1.5f, 15f), theme.Accent);
            }
            _overlayTargets.Add((newRow, () =>
            {
                _tagFocusField = 0;
                _tagNewCaret = _tagNewInput.Length;
            }));

            // Row 2: Browse all Tags search input
            var searchRow = new GpuRect(px + 8f, py + 40f, popW - 16f, 28f);
            bool searchFocus = _tagFocusField == 1;
            if (searchFocus || searchRow.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, searchRow, 6f, theme.HoverBackground);
            if (searchFocus)
                GpuDraw.DrawRoundedRect(gpu, searchRow, 6f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.55f), 1f);

            icons.DrawIcon("ic_fluent_search_16_regular.svg", searchRow.X + 8f, searchRow.Y + 7f, 13f, theme.TextMuted);
            var searchTextRect = new GpuRect(searchRow.X + 26f, searchRow.Y + 6f, searchRow.Width - 34f, 18f);
            if (_tagSearchInput.Length > 0)
                GpuDraw.DrawTextFadeRight(gpu, cache, _tagSearchInput, searchTextRect, theme.TextPrimary, 12f);
            else
                GpuDraw.DrawText(gpu, cache, "Browse all Tags", searchTextRect, theme.TextMuted, 12f, bold: true);
            if (searchFocus)
            {
                float cx = MeasureCaretOffset(cache, _tagSearchInput, _tagSearchCaret, _document.EffectiveFontFamily, 12f, searchTextRect.Width);
                GpuDraw.FillRect(gpu, new GpuRect(searchTextRect.X + Math.Min(cx, searchTextRect.Width - 2f), searchTextRect.Y + 1f, 1.5f, 15f), theme.Accent);
            }
            _overlayTargets.Add((searchRow, () =>
            {
                _tagFocusField = 1;
                _tagSearchCaret = _tagSearchInput.Length;
            }));

            // Divider
            GpuDraw.FillRect(gpu, new GpuRect(px + 10f, py + 74f, popW - 20f, 1f), theme.Border);

            // Scrollable, wrapped tag grid
            var listViewport = new GpuRect(px + 8f, py + 80f, popW - 16f, popH - 88f);
            var available = _document.GetAvailableTags(_tagSearchInput);
            _tagGridItems.Clear();
            _tagGridRowStarts.Clear();

            GpuDraw.PushClip(gpu, listViewport);
            try
            {
                if (available.Count == 0)
                {
                    var emptyMsg = string.IsNullOrWhiteSpace(_tagSearchInput)
                        ? "No tags yet — type above to create one"
                        : $"No match — press Enter in New Tag";
                    GpuDraw.DrawText(gpu, cache, emptyMsg, new GpuRect(listViewport.X + 6f, listViewport.Y + 6f, listViewport.Width - 12f, 20f), theme.TextMuted, 11f);
                    _tagMaxScrollY = 0f;
                }
                else
                {
                    float tx = listViewport.X + 4f;
                    float ty = listViewport.Y + 4f - _tagScrollY;
                    float contentStartY = ty;
                    _tagGridRowStarts.Add(0);

                    for (int i = 0; i < available.Count; i++)
                    {
                        var tag = available[i];
                        _tagGridItems.Add(tag);
                        var tLayout = cache.GetOrCreateLayout(tag, _document.EffectiveFontFamily, 11.5f, 128f, bold: false, noWrap: true);
                        float mw = DWriteCom.GetMetrics(tLayout, out var tm) >= 0 ? tm.Width : tag.Length * 7f;
                        float tw = Math.Clamp(mw + 20f, 40f, 140f);

                        if (tx + tw > listViewport.X + listViewport.Width - 4f && tx > listViewport.X + 4f)
                        {
                            tx = listViewport.X + 4f;
                            ty += 28f;
                            _tagGridRowStarts.Add(i);
                        }

                        var tagRect = new GpuRect(tx, ty, tw, 22f);
                        bool isActive = _document.HasTag(tag);
                        bool isKbSel = _tagFocusField == 2 && i == _tagSelectedIndex;
                        bool isHover = tagRect.Contains(_hoverX, _hoverY);

                        if (isActive)
                        {
                            var activeBg = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, theme.IsDark ? 0.36f : 0.22f);
                            GpuDraw.FillRoundedRect(gpu, tagRect, 6f, activeBg);
                        }
                        else
                        {
                            GpuDraw.FillInteractiveSurface(gpu, tagRect, 6f, theme, false, isHover ? 1f : 0f);
                        }
                        if (isKbSel || isActive)
                            GpuDraw.DrawRoundedRect(gpu, tagRect, 6f, isKbSel ? theme.TextPrimary : theme.Accent, isKbSel ? 1.25f : 1f);

                        GpuDraw.PushClip(gpu, new GpuRect(tagRect.X + 8f, tagRect.Y, tw - 16f, tagRect.Height));
                        GpuDraw.DrawTextFadeRight(gpu, cache, tag, new GpuRect(tagRect.X + 8f, tagRect.Y + 3f, tw - 16f, 16f),
                            theme.TextPrimary, 11.5f);
                        GpuDraw.PopClip(gpu);

                        if (tagRect.Y + tagRect.Height >= listViewport.Y && tagRect.Y <= listViewport.Y + listViewport.Height)
                        {
                            var tagCopy = tag;
                            _overlayTargets.Add((tagRect, () =>
                            {
                                if (_document.HasTag(tagCopy))
                                {
                                    _tagRemoving.Add(tagCopy);
                                    _document.RemoveTag(tagCopy);
                                }
                                else
                                {
                                    _tagRemoving.Remove(tagCopy);
                                    _document.AddTag(tagCopy);
                                }
                            }));
                        }

                        tx += tw + 6f;
                    }

                    float totalH = (ty - contentStartY) + 30f;
                    _tagMaxScrollY = Math.Max(0f, totalH - listViewport.Height);
                    _tagScrollY = Math.Clamp(_tagScrollY, 0f, _tagMaxScrollY);
                }
            }
            finally
            {
                GpuDraw.PopClip(gpu);
            }
        });
    }

    private static float MeasureCaretOffset(TextLayoutCache cache, string text, int caret, string fontFamily, float fontSize, float maxW)
    {
        if (caret <= 0 || text.Length == 0) return 0f;
        int clamped = Math.Clamp(caret, 0, text.Length);
        var layout = cache.GetOrCreateLayout(text[..clamped], fontFamily, fontSize, Math.Max(40f, maxW), bold: false, noWrap: true);
        return DWriteCom.GetMetrics(layout, out var m) >= 0 ? m.Width : clamped * 6.5f;
    }

    private void RenderFloatingInputPrompt(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, string label, string value)
    {
        float pw = Math.Min(420f, Math.Max(220f, bounds.Width - 40f));
        var rect = new GpuRect(bounds.X + (bounds.Width - pw) * 0.5f, bounds.Y + 46f, pw, 54f);
        GpuDraw.FillElevatedCard(gpu, rect, 10f, theme, 1f);
        GpuDraw.DrawText(gpu, cache, label, new GpuRect(rect.X + 12f, rect.Y + 6f, pw - 24f, 16f), theme.TextMuted, 10.5f, bold: true);
        var boxR = new GpuRect(rect.X + 10f, rect.Y + 24f, pw - 20f, 22f);
        GpuDraw.FillRoundedRect(gpu, boxR, 5f, theme.CodeBackground);
        GpuDraw.DrawRoundedRect(gpu, boxR, 5f, theme.Accent);
        GpuDraw.DrawText(gpu, cache, string.IsNullOrEmpty(value) ? "Type here…" : value + "|",
            new GpuRect(boxR.X + 8f, boxR.Y + 3f, boxR.Width - 16f, 16f),
            string.IsNullOrEmpty(value) ? theme.TextMuted : theme.TextPrimary, 12f);
    }

    private float RenderMediaCardBlock(GpuDevice gpu, TextLayoutCache cache, WallpaperCache images, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        float cardH = block.Type is "bookmark" or "embed" ? 84f : 58f;
        var cardRect = new GpuRect(x, y, w, cardH);
        GpuDraw.FillRoundedRect(gpu, cardRect, 8f, theme.CodeBackground);
        GpuDraw.DrawRoundedRect(gpu, cardRect, 8f, cardRect.Contains(_hoverX, _hoverY) ? theme.Accent : theme.Border, 1f);

        if (string.IsNullOrEmpty(block.MediaUrl))
        {
            if (_mediaPromptBlockId == block.Id)
            {
                var pText = _mediaPromptInput.Length == 0 ? $"Paste {block.Type} URL and press Enter…" : _mediaPromptInput;
                GpuDraw.DrawText(gpu, cache, pText, new GpuRect(x + 14f, y + cardH * 0.5f - 9f, w - 28f, 20f),
                    _mediaPromptInput.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12f);
            }
            else if (block.Type == "file")
            {
                GpuDraw.DrawText(gpu, cache, "📎 Click to attach a file…", new GpuRect(x + 14f, y + cardH * 0.5f - 9f, w - 28f, 20f), theme.TextSecondary, 12f);
                _overlayTargets.Add((cardRect, () => PickAndAttachMediaFile(block)));
            }
            else
            {
                var label = block.Type switch
                {
                    "bookmark" => "🔖 Click to paste web bookmark URL…",
                    "audio" => "♪ Click to paste audio URL (or attach file)…",
                    "video" => "▶ Click to paste video URL (or attach file)…",
                    _ => "◱ Click to paste embed URL…"
                };
                GpuDraw.DrawText(gpu, cache, label, new GpuRect(x + 14f, y + cardH * 0.5f - 9f, Math.Max(40f, w - 120f), 20f), theme.TextSecondary, 12f);
                if (block.Type is "audio" or "video")
                {
                    var fileBtn = new GpuRect(x + w - 96f, y + cardH * 0.5f - 13f, 82f, 26f);
                    GpuDraw.FillInteractiveSurface(gpu, fileBtn, 4f, theme, false, fileBtn.Contains(_hoverX, _hoverY) ? 1f : 0f);
                    GpuDraw.DrawText(gpu, cache, "Choose file", new GpuRect(fileBtn.X + 8f, fileBtn.Y + 5f, 70f, 16f), theme.TextPrimary, 11f);
                    _overlayTargets.Add((fileBtn, () => PickAndAttachMediaFile(block)));
                    _overlayTargets.Add((new GpuRect(x, y, w - 102f, cardH), () => { _mediaPromptBlockId = block.Id; _mediaPromptInput = string.Empty; }));
                }
                else
                {
                    _overlayTargets.Add((cardRect, () => { _mediaPromptBlockId = block.Id; _mediaPromptInput = string.Empty; }));
                }
            }
            return cardH + 8f;
        }

        string badge = block.Type.ToUpperInvariant();
        string title = string.IsNullOrEmpty(block.MediaTitle) ? block.MediaUrl : block.MediaTitle;
        string sub = block.Type == "file" && block.MediaFileSize > 0
            ? $"{MediaAssetHelper.FormatFileSize(block.MediaFileSize)} · {block.MediaUrl}"
            : (!string.IsNullOrEmpty(block.MediaDescription) ? block.MediaDescription : block.MediaUrl);

        bool hasThumb = !string.IsNullOrEmpty(block.MediaThumbnail) && block.Type is "bookmark" or "embed";
        float textW = hasThumb ? Math.Max(80f, w - 136f) : Math.Max(80f, w - 28f);

        GpuDraw.DrawText(gpu, cache, badge, new GpuRect(x + 14f, y + 10f, 80f, 14f), theme.Accent, 9.5f, bold: true);
        GpuDraw.DrawTextFadeRight(gpu, cache, title, new GpuRect(x + 14f, y + 26f, textW, 20f), theme.TextPrimary, 12.5f, bold: true);
        if (cardH >= 80f)
            GpuDraw.DrawTextFadeRight(gpu, cache, sub, new GpuRect(x + 14f, y + 48f, textW, 18f), theme.TextSecondary, 11f);

        if (hasThumb)
        {
            var thumbRect = new GpuRect(x + w - 112f, y + 8f, 100f, cardH - 16f);
            images.DrawImageFit(MediaAssetHelper.ResolveAssetPath(block.MediaThumbnail, _document?.DocumentPath), thumbRect);
        }

        var openTarget = MediaAssetHelper.ResolveAssetPath(block.MediaUrl, _document?.DocumentPath);
        _overlayTargets.Add((cardRect, () =>
        {
            try
            {
                System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(openTarget) { UseShellExecute = true });
            }
            catch { }
        }));

        return cardH + 8f;
    }

    private void PickAndAttachMediaFile(BlockViewModel block)
    {
        if (_document is null) return;
        var filter = block.Type switch
        {
            "audio" => "Audio\0*.mp3;*.wav;*.m4a;*.ogg;*.flac\0All Files\0*.*\0\0",
            "video" => "Video\0*.mp4;*.mkv;*.webm;*.mov;*.avi\0All Files\0*.*\0\0",
            _ => "All Files\0*.*\0\0"
        };
        var picked = Win32.PickSingleFile(Program.WindowHandle, $"Select {block.Type}", filter);
        if (string.IsNullOrEmpty(picked)) return;
        var rel = MediaAssetHelper.CopyToAssets(picked, _document.DocumentPath) ?? picked;
        _document.SetBlockMetadata(block.Id, "url", rel);
        _document.SetBlockMetadata(block.Id, "title", Path.GetFileName(picked));
        try
        {
            var len = new FileInfo(picked).Length;
            _document.SetBlockMetadata(block.Id, "fileSize", (int)Math.Min(int.MaxValue, len));
        }
        catch { }
    }

    private static int DisplayCaretPos(BlockViewModel block, int rawCaret)
    {
        var pLen = FocusedSyntaxPrefix(block).Length;
        return rawCaret < 0
            ? Math.Max(0, pLen + rawCaret)
            : pLen + block.Inline.ToDisplay(rawCaret);
    }

    private static int HitTestToRawPos(BlockViewModel block, int dispPos)
    {
        var pLen = FocusedSyntaxPrefix(block).Length;
        return dispPos < pLen
            ? dispPos - pLen
            : Math.Clamp(block.Inline.ToRaw(dispPos - pLen), 0, block.Text.Length);
    }

    private void ApplyPrefixEdit(BlockViewModel block, string newFullLine, int newFullCaret)
    {
        if (_document is null) return;
        if (block.Type == "todo")
        {
            if (newFullLine.StartsWith("- [", StringComparison.Ordinal))
            {
                var closeIdx = newFullLine.IndexOf("] ", 3, StringComparison.Ordinal);
                if (closeIdx >= 3 && closeIdx <= 5)
                {
                    var inner = newFullLine[3..closeIdx];
                    var isChecked = inner.Contains('x', StringComparison.OrdinalIgnoreCase);
                    _document.SetChecked(block, isChecked);
                    _document.SetBlockText(block, newFullLine[(closeIdx + 2)..]);
                    _caretIndex = _selectionAnchor = Math.Clamp(newFullCaret - (closeIdx + 2), -6, block.Text.Length);
                    return;
                }
            }
        }
        else if (block.Type == "heading")
        {
            var hashes = newFullLine.TakeWhile(c => c == '#').Count();
            if (hashes is >= 1 and <= 6 && newFullLine.Length > hashes && newFullLine[hashes] == ' ')
            {
                _document.SetBlockType(block.Id, "heading", hashes);
                _document.SetBlockText(block, newFullLine[(hashes + 1)..]);
                _caretIndex = _selectionAnchor = newFullCaret - (hashes + 1);
                return;
            }
        }
        else if (block.Type == "bullet" && newFullLine.StartsWith("- ", StringComparison.Ordinal))
        {
            _document.SetBlockText(block, newFullLine[2..]);
            _caretIndex = _selectionAnchor = newFullCaret - 2;
            return;
        }
        else if (block.Type == "quote" && newFullLine.StartsWith("> ", StringComparison.Ordinal))
        {
            _document.SetBlockText(block, newFullLine[2..]);
            _caretIndex = _selectionAnchor = newFullCaret - 2;
            return;
        }

        _document.SetBlockType(block.Id, "paragraph", 0);
        _document.SetBlockText(block, newFullLine);
        _caretIndex = _selectionAnchor = Math.Clamp(newFullCaret, 0, newFullLine.Length);
    }

    private static string FocusedSyntaxPrefix(BlockViewModel block)
    {
        if (!block.IsFocused) return string.Empty;
        return block.Type switch
        {
            "heading" => new string('#', Math.Clamp(block.HeadingLevel, 1, 6)) + " ",
            "quote" => "> ",
            "callout" => $"> [!{(block.CalloutType is { Length: > 0 } ct ? ct.ToUpperInvariant() : "NOTE")}] ",
            "bullet" => "- ",
            "numberedList" => block.DisplayMarker + " ",
            "todo" => block.Checked ? "- [x] " : "- [ ] ",
            "toggle" => block.IsCollapsed ? "- [+] " : "- [-] ",
            _ => string.Empty
        };
    }

    private static float EstimateBlockHeight(string text, float maxWidth, float fontSize)
    {
        if (text.Length == 0) return fontSize + 8f;
        var charsPerLine = Math.Max(16f, maxWidth / (fontSize * 0.54f));
        var lines = 1;
        var lineChars = 0;
        for (var i = 0; i < text.Length; i++)
        {
            if (text[i] == '\n')
            {
                lines++;
                lineChars = 0;
            }
            else if (++lineChars >= charsPerLine)
            {
                lines++;
                lineChars = 0;
            }
        }
        return Math.Max(fontSize + 8f, lines * (fontSize * 1.42f) + 6f);
    }

    private unsafe nint CreateFormattedLayout(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, string fontName, float fontSize, float maxWidth, bool isBold, ThemePalette theme)
    {
        var prefix = FocusedSyntaxPrefix(block);
        var rawDisplay = block.DisplayText;
        if (_twBlockLimits.TryGetValue(block.Id, out var twCap) && twCap < rawDisplay.Length)
            rawDisplay = rawDisplay[..Math.Clamp(twCap, 0, rawDisplay.Length)];
        var text = prefix + rawDisplay;
        var widthBucket = Math.Max(1, (int)MathF.Round(maxWidth));
        var normFont = TextLayoutCache.NormalizeFontName(fontName);
        // The layout is actually created at the scaled size (see TextLayoutCache),
        // so validation/storage must use the scaled size or editor-size changes
        // would keep hitting the stale layout. Inline code/math runs also bake
        // their fonts into the layout, so those must be part of the key too.
        var scaledFontSize = fontSize * (cache.EditorScalingEnabled ? cache.EditorScaleFactor : 1f);
        var codeFont = TextLayoutCache.NormalizeFontName(Preferences.Instance.ResolveCodeFont());
        var mathFont = TextLayoutCache.NormalizeFontName(Preferences.Instance.ResolveFontFamily("Serif"));
        var revHash = new HashCode();
        foreach (var idx in block.Inline.Revealed) revHash.Add(idx);
        var revealedHash = revHash.ToHashCode();
        // Attribute spans (color/highlight/…) don't change the raw text, so they
        // MUST be part of the cache key or color toggles keep the stale layout.
        var spansHash = new HashCode();
        foreach (var sp in block.EngineSpans)
        {
            spansHash.Add(sp.Kind);
            spansHash.Add(sp.Value);
            spansHash.Add(sp.Start);
            spansHash.Add(sp.End);
        }
        var spansHashValue = spansHash.ToHashCode();
        var accentRgb = (uint)((int)(theme.Accent.R * 255f) << 16 | (int)(theme.Accent.G * 255f) << 8 | (int)(theme.Accent.B * 255f));

        if (_formattedLayoutCache.TryGetValue(block.Id, out var cached) &&
            cached.Layout != 0 &&
            string.Equals(cached.Text, text, StringComparison.Ordinal) &&
            string.Equals(cached.Prefix, prefix, StringComparison.Ordinal) &&
            string.Equals(cached.Font, normFont, StringComparison.Ordinal) &&
            Math.Abs(cached.FontSize - scaledFontSize) < 0.05f &&
            string.Equals(cached.CodeFont, codeFont, StringComparison.Ordinal) &&
            string.Equals(cached.MathFont, mathFont, StringComparison.Ordinal) &&
            cached.WidthBucket == widthBucket &&
            cached.Bold == isBold &&
            string.Equals(cached.Align, block.Align, StringComparison.Ordinal) &&
            cached.RevealedHash == revealedHash &&
            cached.SpansHash == spansHashValue &&
            cached.IsDark == theme.IsDark &&
            cached.AccentRgb == accentRgb)
        {
            return cached.Layout;
        }

        if (cached is not null && cached.Layout != 0)
            DWriteCom.Release(cached.Layout);

        var runs = block.Type == "code"
            ? CodeHighlighter.Tokenize(rawDisplay, block.CodeLanguage)
            : block.Inline.Runs;
        var fmt = cache.GetFormat(fontName, fontSize, isBold, false);
        var layout = cache.CreateLayout(text.Length == 0 ? " " : text, fmt, widthBucket);

        DWriteCom.SetTextAlignment(layout, block.Align switch { "center" => 2, "right" => 1, _ => 0 });

        if (prefix.Length > 0)
        {
            var mutedBrush = (nint)gpu.GetEffectBrush(theme.TextMuted.ToD2D());
            DWriteCom.SetDrawingEffect(layout, mutedBrush, 0, (uint)prefix.Length);
        }

        if (runs.Count > 0)
        {
            var mutedBrush = (nint)gpu.GetEffectBrush(theme.TextMuted.ToD2D());
            var accentBrush = (nint)gpu.GetEffectBrush(theme.Accent.ToD2D());

            foreach (var run in runs)
            {
                var start = (uint)Math.Clamp(prefix.Length + run.Start, 0, text.Length);
                var len = (uint)Math.Clamp(run.Length, 0, text.Length - (int)start);
                if (len == 0) continue;

                if (run.IsSyntax)
                {
                    DWriteCom.SetDrawingEffect(layout, mutedBrush, start, len);
                    continue;
                }

                switch (run.Format)
                {
                    case "bold": DWriteCom.SetFontWeight(layout, 700, start, len); break;
                    case "italic": DWriteCom.SetFontStyle(layout, 2, start, len); break;
                    case "bolditalic":
                        DWriteCom.SetFontWeight(layout, 700, start, len);
                        DWriteCom.SetFontStyle(layout, 2, start, len);
                        break;
                    case "underline": DWriteCom.SetUnderline(layout, true, start, len); break;
                    case "link":
                    case "autolink":
                    case "reflink":
                        DWriteCom.SetUnderline(layout, true, start, len);
                        DWriteCom.SetDrawingEffect(layout, accentBrush, start, len);
                        break;
                    case "strike": DWriteCom.SetStrikethrough(layout, true, start, len); break;
                    case "code":
                    case "kbd":
                        DWriteCom.SetFontFamilyName(layout, codeFont, start, len);
                        break;
                    case "subscript":
                    case "superscript":
                    case "sub":
                    case "sup":
                        DWriteCom.SetFontSize(layout, scaledFontSize * 0.78f, start, len);
                        break;
                    case "math":
                        DWriteCom.SetFontFamilyName(layout, mathFont, start, len);
                        DWriteCom.SetDrawingEffect(layout, accentBrush, start, len);
                        break;
                    case "mention":
                    case "issueref":
                    case "footnoteRef":
                        DWriteCom.SetDrawingEffect(layout, accentBrush, start, len);
                        break;
                    case "mark":
                    case "comment":
                        DWriteCom.SetDrawingEffect(layout, mutedBrush, start, len);
                        break;
                    case "highlight":
                        break; // background painted in the surface render pass
                    case "code-kw":
                        DWriteCom.SetDrawingEffect(layout, (nint)gpu.GetEffectBrush(GpuColor.FromHex(0xC084FC).ToD2D()), start, len);
                        break;
                    case "code-str":
                        DWriteCom.SetDrawingEffect(layout, (nint)gpu.GetEffectBrush(GpuColor.FromHex(0x4ADE80).ToD2D()), start, len);
                        break;
                    case "code-num":
                        DWriteCom.SetDrawingEffect(layout, (nint)gpu.GetEffectBrush(GpuColor.FromHex(0xFB923C).ToD2D()), start, len);
                        break;
                    case "code-com":
                        DWriteCom.SetFontStyle(layout, 2, start, len);
                        DWriteCom.SetDrawingEffect(layout, mutedBrush, start, len);
                        break;
                    default:
                        if (run.Format is { } runFmt && runFmt.StartsWith("color:", StringComparison.Ordinal))
                        {
                            var brush = (nint)gpu.GetEffectBrush(Phase0ColorBrush(runFmt["color:".Length..]).ToD2D());
                            DWriteCom.SetDrawingEffect(layout, brush, start, len);
                        }
                        break;
                }
            }
        }
        _formattedLayoutCache[block.Id] = new CachedFormattedLayout(
            text, prefix, normFont, scaledFontSize, widthBucket, isBold, block.Align, revealedHash, spansHashValue, theme.IsDark, accentRgb, codeFont, mathFont, layout);
        return layout;
    }

    private static void DrawSelectionHighlight(GpuDevice gpu, nint layout, float originX, float originY, float maxWidth, uint start, uint end, int textLen, GpuColor tint)
    {
        var s = Math.Min(start, (uint)textLen);
        var e = Math.Min(end, (uint)textLen);
        if (e <= s) return;

        if (DWriteCom.HitTestTextPosition(layout, s, false, out var x1, out var y1, out var m1) >= 0 &&
            DWriteCom.HitTestTextPosition(layout, e, false, out var x2, out var y2, out var m2) >= 0)
        {
            if (Math.Abs(y2 - y1) < 1f)
            {
                var h = Math.Max(m1.Height, m2.Height);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(originX + x1, originY + y1, Math.Max(4f, x2 - x1), h), 2f, tint);
            }
            else
            {
                // First line from x1 to right edge
                GpuDraw.FillRoundedRect(gpu, new GpuRect(originX + x1, originY + y1, Math.Max(4f, maxWidth - x1), m1.Height), 2f, tint);
                // Middle wrapped lines (if any)
                var midTop = y1 + m1.Height;
                if (y2 - midTop > 1f)
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(originX, originY + midTop, maxWidth, y2 - midTop), 2f, tint);
                // Last line from left edge to x2
                if (x2 > 0f)
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(originX, originY + y2, Math.Max(4f, x2), m2.Height), 2f, tint);
            }
        }
    }

    private void RenderSelectionToolbar(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, GpuRect blockRect, float caretX, GpuRect bounds, ThemePalette theme, float visibility, bool interactive)
    {
        var barW = 396f;
        var barH = 34f;
        var aboveY = blockRect.Y - barH - 8f;
        var targetBarY = aboveY >= bounds.Y + 4f ? aboveY : blockRect.Y + blockRect.Height + 6f;
        var targetBarX = Math.Clamp(caretX - barW * 0.5f, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - barW - 4f));
        var barX = Program.Motion.Damp("editor.selBarX", targetBarX, 16f);
        var barY = Program.Motion.Spring("editor.selBarSpringY", targetBarY, 320f, 18f) + (1f - visibility) * 6f;
        var barRect = new GpuRect(barX, barY, barW, barH);
        var layerRect = new GpuRect(barRect.X - 16f, barRect.Y - 16f, barRect.Width + 32f, barRect.Height + 32f);
        GpuDraw.PushOpacityLayer(gpu, layerRect, visibility);
        try
        {
        GpuDraw.FillNeumorphicRaised(gpu, barRect, 6f, theme, meshOpacity: 0.85f);

        var actions = new (string Icon, string Format, bool IsAlign)[]
        {
            ("ic_fluent_text_bold_16_regular.svg", "bold", false),
            ("ic_fluent_text_italic_16_regular.svg", "italic", false),
            ("ic_fluent_text_underline_16_regular.svg", "underline", false),
            ("ic_fluent_text_strikethrough_16_regular.svg", "strike", false),
            ("ic_fluent_text_subscript_16_regular.svg", "sub", false),
            ("ic_fluent_text_superscript_16_regular.svg", "sup", false),
            ("ic_fluent_align_left_16_regular.svg", "left", true),
            ("ic_fluent_align_center_vertical_16_regular.svg", "center", true),
            ("ic_fluent_align_right_16_regular.svg", "right", true),
        };

        var focusedBlock = _document?.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
        float bx = barRect.X + 8f;
        foreach (var (icon, fmt, isAlign) in actions)
        {
            var btnRect = new GpuRect(bx, barRect.Y + 4f, 28f, 26f);
            bool isActive = focusedBlock is not null && (isAlign
                ? focusedBlock.Align == fmt
                : focusedBlock.Inline.Spans.Any(s => s.Format == fmt && s.RawEnd > SelStart && s.RawStart < SelEnd));
            var ht = Program.Motion.Damp($"selbar.{fmt}", btnRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);

            GpuDraw.FillInteractiveSurface(gpu, btnRect, 4f, theme, isActive, ht);
            if (isActive)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(btnRect.X + 6f, btnRect.Y + btnRect.Height - 3f, btnRect.Width - 12f, 3f), 1.5f, theme.Accent);
            icons.DrawIcon(icon, btnRect.X + 6f, btnRect.Y + 4f, 16f, isActive ? theme.Accent : theme.TextPrimary);
            var captured = fmt;
            var align = isAlign;
            if (interactive)
            {
                _overlayTargets.Add((btnRect, () =>
                {
                    if (_document is null) return;
                    if (align) _document.SetBlockMetadata(_focusedBlockId, "align", captured);
                    else _document.ToggleFormat(_focusedBlockId, SelStart, SelEnd, captured);
                }));
            }
            bx += 32f;
        }

        // Clear Format button
        var clearRect = new GpuRect(bx, barRect.Y + 4f, 28f, 26f);
        var clearHt = Program.Motion.Damp("selbar.clear", clearRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, clearRect, 4f, theme, false, clearHt);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(clearRect.X + 9f, clearRect.Y + 4f, 14f, 18f), theme.TextSecondary, 13f);
        if (interactive)
            _overlayTargets.Add((clearRect, () => _document?.ClearBlockFormat(_focusedBlockId, SelStart, SelEnd)));
        bx += 32f;

        bx = RenderSpanToolbarButtons(gpu, cache, icons, barRect, bx, theme, interactive, focusedBlock);

        // Inline AI Sparkle button
        var aiBtnRect = new GpuRect(bx, barRect.Y + 4f, 28f, 26f);
        var aiHt = Program.Motion.Damp("selbar.ai", aiBtnRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, aiBtnRect, 4f, theme, Program.ViewModel.Harness.IsInlineEditOpen, aiHt);
        icons.DrawIcon("ic_fluent_sparkle_16_regular.svg", aiBtnRect.X + 6f, aiBtnRect.Y + 5f, 16f, theme.Accent);
        if (interactive)
        {
            _overlayTargets.Add((aiBtnRect, () =>
            {
                var sel = string.Empty;
                if (focusedBlock is not null && SelEnd > SelStart && SelEnd <= focusedBlock.Text.Length)
                    sel = focusedBlock.Text[SelStart..SelEnd];
                Program.ViewModel.Harness.OpenInlineAi(sel);
            }));
        }
        }
        finally
        {
            GpuDraw.PopLayer(gpu);
        }
    }

    private void RenderLinkUrlPrompt(GpuDevice gpu, TextLayoutCache cache, GpuRect blockRect, GpuRect bounds, ThemePalette theme)
    {
        var rect = new GpuRect(blockRect.X, Math.Max(bounds.Y + 4f, blockRect.Y - 40f), 280f, 30f);
        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.TabActiveBackground);
        GpuDraw.DrawRoundedRect(gpu, rect, 6f, theme.Accent);
        var text = _linkUrlInput.Length == 0 ? "Paste URL and press Enter…" : _linkUrlInput;
        GpuDraw.DrawText(gpu, cache, text, new GpuRect(rect.X + 10f, rect.Y + 6f, rect.Width - 20f, 18f),
            _linkUrlInput.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12f);
    }

    private void RenderSlashMenu(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, float caretX, float caretY, GpuRect bounds, ThemePalette theme, float visibility, bool interactive)
    {
        var maxVisible = 8;
        var count = Math.Min(maxVisible, _commandMenu.Items.Count);
        var menuH = count * 28f + 12f;
        var belowY = caretY + 24f;
        var targetMenuY = belowY + menuH <= bounds.Y + bounds.Height - 4f
            ? belowY
            : Math.Max(bounds.Y + 4f, caretY - menuH - 4f);
        var menuY = Program.Motion.Spring("editor.slashMenuSpringY", targetMenuY, 320f, 18f) + (1f - visibility) * 6f;
        var menuX = Math.Clamp(caretX, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - 224f));
        var menuRect = new GpuRect(menuX, menuY, 220f, menuH);
        var layerRect = new GpuRect(menuRect.X - 16f, menuRect.Y - 16f, menuRect.Width + 32f, menuRect.Height + 32f);
        GpuDraw.PushOpacityLayer(gpu, layerRect, visibility);
        try
        {
        GpuDraw.FillNeumorphicRaised(gpu, menuRect, 6f, theme, meshOpacity: 0.85f);

        var start = Math.Clamp(_slashScrollOffset, 0, Math.Max(0, _commandMenu.Items.Count - count));
        for (int i = 0; i < count; i++)
        {
            var item = _commandMenu.Items[start + i];
            var rowRect = new GpuRect(menuRect.X + 6f, menuRect.Y + 6f + i * 28f, menuRect.Width - 12f, 26f);
            if (item.IsSelected)
            {
                var selY = Program.Motion.Damp("editor.slashSelY", rowRect.Y, 22f);
                var selRect = new GpuRect(rowRect.X, selY, rowRect.Width, rowRect.Height);
                GpuDraw.FillInteractiveSurface(gpu, selRect, 4f, theme, true);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(selRect.X, selRect.Y + 4f, 3f, selRect.Height - 8f), 1.5f, theme.Accent);
            }
            else if (!item.IsHeader)
            {
                var ht = Program.Motion.Damp($"slash.hover.{item.Label}", rowRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
                GpuDraw.FillInteractiveSurface(gpu, rowRect, 4f, theme, false, ht);
            }
            bool isGridItem = !item.IsHeader && item.ActionId.StartsWith("grid:", StringComparison.Ordinal);
            if (isGridItem)
                icons.DrawIcon(GridFluentIcon, rowRect.X + 8f, rowRect.Y + 5f, 15f, theme.TextSecondary);
            float textOffset = isGridItem ? 28f : 8f;
            GpuDraw.DrawText(gpu, cache, item.Label, new GpuRect(rowRect.X + textOffset, rowRect.Y + 5f, rowRect.Width - textOffset - 8f, 18f),
                item.IsHeader ? theme.TextMuted : theme.TextPrimary, 12f, bold: item.IsHeader);
            if (!item.IsHeader && interactive)
            {
                var captured = item;
                _overlayTargets.Add((rowRect, () => ApplyCommandMenuItem(captured)));
            }
        }
        }
        finally
        {
            GpuDraw.PopLayer(gpu);
        }
    }

    private void RenderLinkMenu(GpuDevice gpu, TextLayoutCache cache, float caretX, float caretY, GpuRect bounds, ThemePalette theme)
    {
        var count = Math.Min(8, _linkMatches.Count);
        var menuH = count * 26f + 10f;
        var belowY = caretY + 24f;
        var menuY = belowY + menuH <= bounds.Y + bounds.Height - 4f
            ? belowY
            : Math.Max(bounds.Y + 4f, caretY - menuH - 4f);
        var menuX = Math.Clamp(caretX, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - 224f));
        var menuRect = new GpuRect(menuX, menuY, 220f, menuH);
        GpuDraw.FillNeumorphicRaised(gpu, menuRect, 6f, theme, meshOpacity: 0.85f);

        for (int i = 0; i < count; i++)
        {
            var title = _linkMatches[i];
            var rowRect = new GpuRect(menuRect.X + 6f, menuRect.Y + 5f + i * 26f, menuRect.Width - 12f, 24f);
            if (i == _linkSelectedIndex)
                GpuDraw.FillRoundedRect(gpu, rowRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, title, new GpuRect(rowRect.X + 8f, rowRect.Y + 4f, rowRect.Width - 16f, 18f), theme.TextPrimary, 12f);
            var captured = title;
            _overlayTargets.Add((rowRect, () => ApplyWikiLink(captured)));
        }
    }

    private void ApplyCommandMenuItem(CommandMenuItemViewModel item)
    {
        _slashMenuOpen = false;
        if (_document is null) return;
        var block = _document.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
        if (block is null) return;

        var clean = block.Text.Remove(_slashStartPos, Math.Max(0, _caretIndex - _slashStartPos));
        _document.SetBlockText(block, clean);
        if (item.Option is not null)
        {
            _document.SetBlockType(block.Id, item.Option.Name, item.Option.HeadingLevel);
        }
        else if (item.ActionId.StartsWith("grid:", StringComparison.Ordinal))
        {
            ApplyGridSlashAction(block, item.ActionId);
        }
        _caretIndex = _selectionAnchor = _slashStartPos;
    }

    private void ApplyWikiLink(string title)
    {
        _linkMenuOpen = false;
        if (_document is null) return;
        var block = _document.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
        if (block is null) return;

        var prefix = block.Text[.._linkStartPos];
        var suffix = block.Text[Math.Clamp(_caretIndex, _linkStartPos, block.Text.Length)..];
        var inserted = $"[[{title}]]";
        _document.SetBlockText(block, prefix + inserted + suffix);
        _caretIndex = _selectionAnchor = prefix.Length + inserted.Length;
    }

    public bool OnPointerDown(float x, float y)
    {
        if (_blockMenuOpen && !_blockMenuRect.Contains(x, y) && !(_turnIntoOpen && _turnIntoRect.Contains(x, y)) && !(_colorOpen && _colorRect.Contains(x, y))) CloseBlockMenu();
        if (_commentsPanelOpen && !_commentsPanelRect.Contains(x, y)) _commentsPanelOpen = false;
        if (TryStartGridColumnResize(x, y))
            return true;
        if (TryStartTimelineDrag(x, y))
            return true;
        if (TryHandleGridSelectionClick(x, y))
            return true;
        foreach (var (rect, blockId, divIdx, totalW, ratios) in _columnResizeHandles)
        {
            if (rect.Contains(x, y))
            {
                _resizingColumnsBlockId = blockId;
                _resizingColumnsDividerIdx = divIdx;
                _resizingColumnsStartX = x;
                _resizingColumnsWidth = totalW;
                _resizingColumnsStartRatios = (float[])ratios.Clone();
                return true;
            }
        }
        foreach (var (rect, blockId, edge, maxW, startRatio) in _imageResizeHandles)
        {
            if (rect.Contains(x, y))
            {
                _resizingImageBlockId = blockId;
                _resizingImageEdge = edge;
                _resizingImageStartX = x;
                _resizingImageMaxW = maxW;
                _resizingImageStartRatio = startRatio;
                return true;
            }
        }
        foreach (var (rect, blockId) in _dragHandles)
        {
            if (rect.Contains(x, y))
            {
                _pendingHandleBlockId = blockId;
                _pendingHandleRect = rect;
                _handleDownY = y;
                _dragPointerY = y;
                return true;
            }
        }
        _selectedBlockIds.Clear();
        _findFieldActive = false;

        for (int i = _overlayTargets.Count - 1; i >= 0; i--)
        {
            if (_overlayTargets[i].Rect.Contains(x, y))
            {
                _overlayTargets[i].OnClick();
                return true;
            }
        }
        _iconPickerOpen = false;
        _tagMenuOpen = false;

        if (_coverHitRect.Width > 0f && _coverHitRect.Contains(x, y) && _document is not null)
        {
            _draggingCover = true;
            _coverRepositionStartY = y;
            _coverRepositionStartOffset = _document.CoverOffsetY;
            return true;
        }

        if (IsTypewriterActive)
            CompleteTypewriterReveal();

        if (x >= _lastBounds.X && x < _lastPaperX + 32f && y >= _lastBounds.Y && y <= _lastBounds.Y + _lastBounds.Height)
        {
            _isMarqueeSelecting = true;
            _marqueeStartY = _marqueeEndY = y;
            _selectedBlockIds.Clear();
            return true;
        }

        _editingTableBlockId = string.Empty;
        foreach (var hb in _blockHitBoxes)
        {
            if (hb.RowRect.Contains(x, y))
            {
                _focusedBlockId = hb.Block.Id;
                _slashMenuOpen = false;
                _linkMenuOpen = false;
                _linkInputOpen = false;

                if (TryHitTestRawPos(hb, x, y, out var rawPos))
                {
                    _caretIndex = _selectionAnchor = rawPos;
                    _isSelectingText = true;
                    _textDragAnchorBlockId = hb.Block.Id;

                    var spanIdx = hb.Block.Inline.SpanAtRaw(rawPos);
                    if (spanIdx >= 0)
                    {
                        var span = hb.Block.Inline.Spans[spanIdx];
                        var ctrlHeld = (Win32.GetKeyState(Win32.VK_CONTROL) & 0x8000) != 0;
                        if (ctrlHeld && span.Format is "link" or "autolink")
                        {
                            var rawSpan = hb.Block.Text[span.RawStart..span.RawEnd];
                            var url = span.Format == "link"
                                ? rawSpan[(rawSpan.LastIndexOf("](", StringComparison.Ordinal) + 2)..^1]
                                : rawSpan.Trim('<', '>');
                            if (url.StartsWith("www.", StringComparison.OrdinalIgnoreCase))
                                url = "https://" + url;
                            if (Uri.TryCreate(url, UriKind.Absolute, out var parsedUri) &&
                                (parsedUri.Scheme == Uri.UriSchemeHttp || parsedUri.Scheme == Uri.UriSchemeHttps))
                            {
                                try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(parsedUri.AbsoluteUri) { UseShellExecute = true }); }
                                catch { /* ignore launch failures */ }
                            }
                        }
                        else if (span.Format == "footnoteRef")
                        {
                            var fnId = hb.Block.Text[(span.RawStart + 2)..(span.RawEnd - 1)];
                            var target = _document?.Blocks.FirstOrDefault(b =>
                                b.Type == "footnote" && b.Text.StartsWith($"[^{fnId}]:", StringComparison.Ordinal));
                            if (target is not null)
                            {
                                _focusedBlockId = target.Id;
                                _caretIndex = _selectionAnchor = 0;
                            }
                        }
                    }
                }
                else
                {
                    _caretIndex = _selectionAnchor = hb.Block.Text.Length;
                }
                return true;
            }
        }
        return false;
    }

    private static bool TryHitTestRawPos(BlockHitBox hb, float x, float y, out int rawPos)
    {
        rawPos = 0;
        if (hb.Layout == 0) return false;
        var localX = Math.Max(0f, x - hb.TextRect.X);
        var localY = Math.Max(0f, y - hb.TextRect.Y);
        if (DWriteCom.HitTestPoint(hb.Layout, localX, localY, out var trailing, out _, out var hm) < 0)
            return false;
        var dispPos = (int)hm.TextPosition + (trailing ? 1 : 0);
        rawPos = HitTestToRawPos(hb.Block, dispPos);
        return true;
    }

    private GpuRect? _lastSelBarBlockRect;
    private float _lastSelBarCaretX;
    private float _lastSlashCaretX;
    private float _lastSlashCaretY;
    private float _hoverX = -1f;
    private float _hoverY = -1f;
    private int _lastOverlayHoverIdx = -1;

    public bool OnPointerMove(float x, float y)
    {
        _hoverX = x;
        _hoverY = y;
        if (_draggingCover && _document is not null && (Win32.GetKeyState(0x01) & 0x8000) != 0)
        {
            float dy = (y - _coverRepositionStartY) / 180f;
            _document.SetCoverOffsetY(_coverRepositionStartOffset - dy);
            return true;
        }
        if (_resizingColumnsBlockId is not null && _resizingColumnsDividerIdx >= 0 &&
            _resizingColumnsStartRatios is not null && _resizingColumnsWidth > 0f)
        {
            int idx = _resizingColumnsDividerIdx;
            float dx = (x - _resizingColumnsStartX) / _resizingColumnsWidth;
            float sum = _resizingColumnsStartRatios[idx] + _resizingColumnsStartRatios[idx + 1];
            float nextLeft = Math.Clamp(_resizingColumnsStartRatios[idx] + dx, 0.15f, Math.Max(0.15f, sum - 0.15f));
            float nextRight = sum - nextLeft;
            var live = (float[])_resizingColumnsStartRatios.Clone();
            live[idx] = nextLeft;
            live[idx + 1] = nextRight;
            _columnRatiosCache[_resizingColumnsBlockId] = live;
            return true;
        }
        if (_resizingImageBlockId is not null && _resizingImageMaxW > 0f && _document is not null)
        {
            float dx = (x - _resizingImageStartX) * _resizingImageEdge;
            double nextRatio = Math.Clamp(_resizingImageStartRatio + dx / _resizingImageMaxW, 0.2, 1.0);
            _document.SetImageWidthRatio(_resizingImageBlockId, nextRatio);
            return true;
        }
        if (HandleGridColumnResizeMove(x))
            return true;
        if (TryMoveTimelineDrag(x))
            return true;
        if (_resizingTableBlockId is not null && _resizingColIndex >= 0 &&
            _tableColRatios.TryGetValue(_resizingTableBlockId, out var ratios) &&
            _resizingColIndex + 1 < ratios.Length && _resizingTableW > 0f)
        {
            float dx = x - _resizingStartX;
            float sum = _resizingStartLeftW + _resizingStartRightW;
            float newLeft = Math.Clamp(_resizingStartLeftW + dx, 72f, Math.Max(72f, sum - 72f));
            float newRight = sum - newLeft;
            ratios[_resizingColIndex] = newLeft / _resizingTableW;
            ratios[_resizingColIndex + 1] = newRight / _resizingTableW;
            return true;
        }
        if (_pendingHandleBlockId is not null && MathF.Abs(y - _handleDownY) > 4f)
        {
            _draggingBlockId = _pendingHandleBlockId;
            _pendingHandleBlockId = null;
            if (!_selectedBlockIds.Contains(_draggingBlockId))
                _selectedBlockIds.Clear();
        }
        if (_draggingBlockId is not null)
        {
            _dragPointerY = y;
            return true;
        }
        if (_isMarqueeSelecting)
        {
            _marqueeEndY = y;
            float top = Math.Min(_marqueeStartY, _marqueeEndY);
            float bottom = Math.Max(_marqueeStartY, _marqueeEndY);
            _selectedBlockIds.Clear();
            foreach (var mhb in _blockHitBoxes)
            {
                if (mhb.RowRect.Y + mhb.RowRect.Height >= top && mhb.RowRect.Y <= bottom)
                    _selectedBlockIds.Add(mhb.Block.Id);
            }
            if (_selectedBlockIds.Count > 0)
                _selectionAnchor = _caretIndex;
            return true;
        }
        _hoveredBlockId = null;
        foreach (var hoverHb in _blockHitBoxes)
        {
            if (hoverHb.RowRect.Contains(x, y))
            {
                _hoveredBlockId = hoverHb.Block.Id;
                break;
            }
        }
        if (!_isSelectingText)
        {
            int overIdx = -1;
            for (int i = _overlayTargets.Count - 1; i >= 0; i--)
            {
                if (_overlayTargets[i].Rect.Contains(x, y))
                {
                    overIdx = i;
                    break;
                }
            }
            if (overIdx != _lastOverlayHoverIdx)
            {
                _lastOverlayHoverIdx = overIdx;
                return true;
            }
            return overIdx >= 0;
        }
        if (_textDragAnchorBlockId is not null && _document is not null)
        {
            foreach (var curHb in _blockHitBoxes)
            {
                if (y >= curHb.RowRect.Y && y <= curHb.RowRect.Y + curHb.RowRect.Height)
                {
                    if (curHb.Block.Id != _textDragAnchorBlockId)
                    {
                        var ids = _document.Blocks.Select(b => b.Id).ToList();
                        int a = ids.IndexOf(_textDragAnchorBlockId);
                        int b = ids.IndexOf(curHb.Block.Id);
                        if (a >= 0 && b >= 0)
                        {
                            _selectedBlockIds.Clear();
                            for (int i = Math.Min(a, b); i <= Math.Max(a, b); i++)
                                _selectedBlockIds.Add(ids[i]);
                            _selectionAnchor = _caretIndex;
                            return true;
                        }
                    }
                    break;
                }
            }
        }
        var hb = _blockHitBoxes.FirstOrDefault(b => b.Block.Id == _focusedBlockId);
        if (hb is not null && TryHitTestRawPos(hb, x, y, out var rawPos))
        {
            _caretIndex = rawPos;
            return true;
        }
        return false;
    }

    public void ClearPointerHover()
    {
        _hoverX = _hoverY = -1f;
        _hoveredBlockId = null;
        _lastOverlayHoverIdx = -1;
    }

    public void OnPointerUp()
    {
        _draggingCover = false;
        if (_resizingColumnsBlockId is not null && _columnRatiosCache.TryGetValue(_resizingColumnsBlockId, out var finalRatios))
            _document?.SetColumnRatios(_resizingColumnsBlockId, finalRatios);
        _resizingColumnsBlockId = null;
        _resizingColumnsDividerIdx = -1;
        _resizingColumnsStartRatios = null;
        _resizingImageBlockId = null;
        _resizingTableBlockId = null;
        _resizingColIndex = -1;
        CommitGridColumnResize();
        CommitTimelineDrag();
        if (_pendingHandleBlockId is not null)
        {
            var clickedId = _pendingHandleBlockId;
            _pendingHandleBlockId = null;
            bool ctrlHeld = (Win32.GetKeyState(Win32.VK_CONTROL) & 0x8000) != 0;
            bool shiftHeld = (Win32.GetKeyState(Win32.VK_SHIFT) & 0x8000) != 0;
            if (shiftHeld && _lastSelectedBlockId is not null && _document is not null)
            {
                var ids = _document.Blocks.Select(b => b.Id).ToList();
                int a = ids.IndexOf(_lastSelectedBlockId);
                int b = ids.IndexOf(clickedId);
                if (a >= 0 && b >= 0)
                {
                    if (!ctrlHeld) _selectedBlockIds.Clear();
                    for (int i = Math.Min(a, b); i <= Math.Max(a, b); i++)
                        _selectedBlockIds.Add(ids[i]);
                }
            }
            else if (ctrlHeld)
            {
                if (!_selectedBlockIds.Remove(clickedId))
                    _selectedBlockIds.Add(clickedId);
                _lastSelectedBlockId = clickedId;
            }
            else
            {
                _selectedBlockIds.Clear();
                var clickedBlock = _document?.Blocks.FirstOrDefault(b => b.Id == clickedId);
                _caretIndex = _selectionAnchor = Math.Clamp(_caretIndex, 0, clickedBlock?.Text.Length ?? 0);
                _selectionAnchorBlockId = clickedId;
                _focusedBlockId = clickedId;
                OpenBlockMenu(clickedId, _pendingHandleRect);
            }
            _focusedBlockId = clickedId;
            if (_selectedBlockIds.Count > 0 && _selectedBlockIds.Contains(clickedId))
                _selectionAnchor = _caretIndex;
        }
        if (_draggingBlockId is not null && _document is not null)
        {
            var (parentId, dest) = ResolveDropTarget(_draggingBlockId, _dragPointerY);
            if (_selectedBlockIds.Count > 1 && _selectedBlockIds.Contains(_draggingBlockId))
            {
                var ordered = _document.Blocks
                    .Where(b => _selectedBlockIds.Contains(b.Id))
                    .Select(b => b.Id)
                    .ToList();
                _document.BeginUndoGroup();
                try
                {
                    for (int i = 0; i < ordered.Count; i++)
                        _document.MoveBlockToParent(ordered[i], parentId, dest + i);
                }
                finally { _document.EndUndoGroup(); }
            }
            else
            {
                _document.MoveBlockToParent(_draggingBlockId, parentId, dest);
            }
            _draggingBlockId = null;
        }
        _isMarqueeSelecting = false;
        _textDragAnchorBlockId = null;
        _isSelectingText = false;
    }

    public void OnWheel(int delta)
    {
        if (TryHandleGridWheel(delta)) return;
        if (HandleBlockMenuWheel(delta)) return;
        if (HandleMentionWheel(delta)) return;
        if (_iconPickerOpen)
        {
            _emojiScrollY = Math.Clamp(_emojiScrollY - Math.Sign(delta) * 44f, 0f, _emojiMaxScrollY);
            return;
        }

        if (_tagMenuOpen)
        {
            _tagScrollY = Math.Clamp(_tagScrollY - Math.Sign(delta) * 24f, 0f, _tagMaxScrollY);
            return;
        }
        if (_slashMenuOpen)
        {
            var maxOffset = Math.Max(0, _commandMenu.Items.Count - 8);
            _slashScrollOffset = Math.Clamp(_slashScrollOffset - Math.Sign(delta), 0, maxOffset);
            return;
        }
        if (HasSelection || _linkMenuOpen || _linkInputOpen) return;
        if (IsTypewriterActive) _twUserScrolled = true;
        Program.Motion.AddScrollImpulse($"editor.{_instanceId}.scrollY", -delta * 0.45f, 0f, _maxScrollY);
    }

    public bool OnChar(char ch)
    {
        if (_document is null || char.IsControl(ch)) return false;
        if (IsTypewriterActive) CompleteTypewriterReveal();
        if (_document.IsPageLocked) return false;

        if (HandlePhase0Char(ch)) return true;

        if (_iconPickerOpen)
        {
            int pos = Math.Clamp(_emojiSearchCaret, 0, _emojiSearchInput.Length);
            _emojiSearchInput = _emojiSearchInput.Insert(pos, ch.ToString());
            _emojiSearchCaret = pos + 1;
            _emojiScrollY = 0f;
            _emojiSelectedIndex = 0;
            return true;
        }

        if (_tagMenuOpen)
        {
            if (_tagFocusField == 0)
            {
                if (_tagNewInput.Length < Templnote.Core.TagStore.MaxTagLength)
                {
                    int pos = Math.Clamp(_tagNewCaret, 0, _tagNewInput.Length);
                    _tagNewInput = _tagNewInput.Insert(pos, ch.ToString());
                    _tagNewCaret = pos + 1;
                }
            }
            else
            {
                _tagFocusField = 1;
                if (_tagSearchInput.Length < Templnote.Core.TagStore.MaxTagLength)
                {
                    int pos = Math.Clamp(_tagSearchCaret, 0, _tagSearchInput.Length);
                    _tagSearchInput = _tagSearchInput.Insert(pos, ch.ToString());
                    _tagSearchCaret = pos + 1;
                    _tagScrollY = 0f;
                    _tagSelectedIndex = 0;
                }
            }
            return true;
        }
        if (_editingSyncedBlockId is not null)
        {
            _editingSyncedText += ch;
            return true;
        }

        if (_linkInputOpen)
        {
            _linkUrlInput += ch;
            return true;
        }
        if (HandleGridPopoverChar(ch)) return true;

        if (_mediaPromptBlockId is not null)
        {
            _mediaPromptInput += ch;
            return true;
        }

        if (_editingCaptionBlockId is not null)
        {
            var capBlock = _document.Blocks.FirstOrDefault(b => b.Id == _editingCaptionBlockId);
            if (capBlock is not null)
            {
                int pos = Math.Clamp(_editingCaptionCaret, 0, _editingCaptionText.Length);
                _editingCaptionText = _editingCaptionText.Insert(pos, ch.ToString());
                _editingCaptionCaret = pos + 1;
                _document.SetBlockText(capBlock, _editingCaptionText, coalesce: true);
            }
            return true;
        }

        if (!string.IsNullOrEmpty(_editingTableBlockId))
        {
            int pos = Math.Clamp(_editingCellCaret, 0, _editingCellText.Length);
            _editingCellText = _editingCellText.Insert(pos, ch.ToString());
            _editingCellCaret = pos + 1;
            _document.SetTableCell(_editingTableBlockId, _editingRowId, _editingColId, _editingCellText);
            return true;
        }

        var block = _document.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId)
            ?? _document.Blocks.FirstOrDefault();
        if (block is null)
        {
            _document.AddBlock("paragraph");
            block = _document.Blocks.LastOrDefault();
            if (block is null) return false;
            _focusedBlockId = block.Id;
            _caretIndex = _selectionAnchor = 0;
        }

        var prefix = FocusedSyntaxPrefix(block);
        if (_caretIndex < 0 && prefix.Length > 0)
        {
            var fullPos = Math.Clamp(prefix.Length + _caretIndex, 0, prefix.Length);
            var fullLine = prefix + block.Text;
            var newFull = fullLine.Insert(fullPos, ch.ToString());
            ApplyPrefixEdit(block, newFull, fullPos + 1);
            return true;
        }

        var s = Math.Max(0, SelStart);
        var e = Math.Max(s, SelEnd);
        if (HasSelection && ch is '*' or '`' or '[' or '(')
        {
            var closeCh = ch switch { '[' => ']', '(' => ')', _ => ch };
            var wrapped = block.Text[..s] + ch + block.Text[s..e] + closeCh + block.Text[e..];
            _document.SetBlockText(block, wrapped);
            _selectionAnchor = s + 1;
            _caretIndex = e + 1;
            return true;
        }
        if (ch == ' ' && s == e && _caretIndex == s && _caretIndex >= 0 && TryAutolinkTokenOnSpace(block)) return true;

        var next = block.Text.Remove(s, e - s).Insert(s, ch.ToString());
        _caretIndex = _selectionAnchor = s + 1;

        if ((ch == ' ' || ch == ']') && _document.AutoFormatBlock(block, next))
        {
            _document.ClearFocusRequest();
            var newPrefixLen = FocusedSyntaxPrefix(block).Length;
            _caretIndex = _selectionAnchor = newPrefixLen > 0
                ? Math.Clamp((s + 1) - newPrefixLen, -newPrefixLen, block.Text.Length)
                : block.Text.Length;
            _slashMenuOpen = false;
            _linkMenuOpen = false;
            return true;
        }

        _document.SetBlockText(block, next, coalesce: true);

        if (ch == '/')
        {
            _slashMenuOpen = true;
            _slashStartPos = s;
            _commandMenu.Query = string.Empty;
        }
        else if (_slashMenuOpen)
        {
            var start = Math.Min(_slashStartPos + 1, next.Length);
            if (_caretIndex < start)
                _slashMenuOpen = false;
            else
                _commandMenu.Query = next[start.._caretIndex];
        }

        UpdateWikiLinkPopup(next);
        UpdateMentionPopup(next);
        _scrollToFocusedBlock = true;
        return true;
    }

    private void UpdateWikiLinkPopup(string text)
    {
        if (_caretIndex <= 0)
        {
            _linkMenuOpen = false;
            return;
        }
        var open = text.LastIndexOf("[[", Math.Max(0, _caretIndex - 1), StringComparison.Ordinal);
        if (open >= 0 && !text[open.._caretIndex].Contains("]]", StringComparison.Ordinal))
        {
            _linkMenuOpen = true;
            _linkStartPos = open;
            var query = text[(open + 2).._caretIndex];
            _linkMatches = Program.ViewModel.Documents
                .Select(d => d.Title)
                .Where(t => t.Length > 0 && t.Contains(query, StringComparison.OrdinalIgnoreCase))
                .Take(8)
                .ToList();
            _linkSelectedIndex = 0;
        }
        else
        {
            _linkMenuOpen = false;
        }
    }

    private bool DeleteSelectionIfAny(BlockViewModel block)
    {
        if (HasCrossBlockSelection) return DeleteSelectionWithCrossBlock();
        if (!HasSelection || _document is null) return false;
        var s = Math.Max(0, SelStart);
        var e = Math.Max(s, SelEnd);
        if (e > s) _document.SetBlockText(block, block.Text.Remove(s, e - s));
        _caretIndex = _selectionAnchor = s;
        return true;
    }

    public bool OnKeyDown(int vk, bool ctrl, bool shift)
    {
        if (!OnKeyDownCore(vk, ctrl, shift)) return false;
        if (vk is Win32.VK_UP or Win32.VK_DOWN or Win32.VK_LEFT or Win32.VK_RIGHT
            or Win32.VK_HOME or Win32.VK_END or Win32.VK_RETURN or Win32.VK_BACK
            or Win32.VK_DELETE or Win32.VK_TAB)
        {
            _scrollToFocusedBlock = true;
        }
        return true;
    }

    private bool OnKeyDownCore(int vk, bool ctrl, bool shift)
    {
        if (_document is null) return false;
        if (IsTypewriterActive) CompleteTypewriterReveal();

        if (_gridCellDocPath is not null && ctrl && (vk is 'Z' or 'Y'))
        {
            if (!CommitGridCellEdit()) return true;
            bool handledGridHistory = vk == Win32.VK_Z
                ? (shift ? Program.ViewModel.RedoGrid() : Program.ViewModel.UndoGrid())
                : Program.ViewModel.RedoGrid();
            if (handledGridHistory) InvalidateGridCache();
            return true;
        }
        if (TryHandleGridUndoRedo(vk, ctrl, shift)) return true;
        if (HandleBlockMenuKey(vk, ctrl, shift)) return true;
        if (HandleFindKey(vk, ctrl, shift)) return true;
        if (HandleCommentComposerKey(vk, ctrl, shift)) return true;

        if (_iconPickerOpen)
        {
            if (vk == Win32.VK_ESCAPE) { _iconPickerOpen = false; return true; }
            if (vk == Win32.VK_BACK)
            {
                if (_emojiSearchCaret > 0 && _emojiSearchInput.Length > 0)
                {
                    int p = Math.Clamp(_emojiSearchCaret, 1, _emojiSearchInput.Length);
                    _emojiSearchInput = _emojiSearchInput.Remove(p - 1, 1);
                    _emojiSearchCaret = p - 1;
                    _emojiScrollY = 0f;
                    _emojiSelectedIndex = 0;
                }
                return true;
            }
            if (vk == Win32.VK_LEFT) { _emojiSelectedIndex = Math.Max(0, _emojiSelectedIndex - 1); EnsureEmojiSelectionVisible(); return true; }
            if (vk == Win32.VK_RIGHT) { _emojiSelectedIndex = Math.Min(Math.Max(0, _emojiFiltered.Count - 1), _emojiSelectedIndex + 1); EnsureEmojiSelectionVisible(); return true; }
            if (vk == Win32.VK_UP) { _emojiSelectedIndex = Math.Max(0, _emojiSelectedIndex - 8); EnsureEmojiSelectionVisible(); return true; }
            if (vk == Win32.VK_DOWN) { _emojiSelectedIndex = Math.Min(Math.Max(0, _emojiFiltered.Count - 1), _emojiSelectedIndex + 8); EnsureEmojiSelectionVisible(); return true; }
            if (vk == Win32.VK_TAB)
            {
                _emojiCategoryIndex = (_emojiCategoryIndex + 1) % FluentEmojiCatalog.Categories.Length;
                _emojiScrollY = 0f;
                _emojiSelectedIndex = 0;
                return true;
            }
            if (vk == Win32.VK_RETURN && _emojiFiltered.Count > 0)
            {
                int idx = Math.Clamp(_emojiSelectedIndex, 0, _emojiFiltered.Count - 1);
                _document.SetPageIcon(_emojiFiltered[idx].Glyph);
                _iconPickerOpen = false;
                return true;
            }
            return true;
        }

        if (_tagMenuOpen)
        {
            if (vk == Win32.VK_ESCAPE) { _tagMenuOpen = false; return true; }
            if (vk == Win32.VK_TAB)
            {
                _tagFocusField = (_tagFocusField + 1) % (_tagGridItems.Count > 0 ? 3 : 2);
                if (_tagFocusField == 2) _tagSelectedIndex = Math.Clamp(_tagSelectedIndex, 0, Math.Max(0, _tagGridItems.Count - 1));
                return true;
            }
            if (vk == Win32.VK_BACK)
            {
                if (_tagFocusField == 0 && _tagNewCaret > 0 && _tagNewInput.Length > 0)
                {
                    int p = Math.Clamp(_tagNewCaret, 1, _tagNewInput.Length);
                    _tagNewInput = _tagNewInput.Remove(p - 1, 1);
                    _tagNewCaret = p - 1;
                }
                else if (_tagFocusField == 1 && _tagSearchCaret > 0 && _tagSearchInput.Length > 0)
                {
                    int p = Math.Clamp(_tagSearchCaret, 1, _tagSearchInput.Length);
                    _tagSearchInput = _tagSearchInput.Remove(p - 1, 1);
                    _tagSearchCaret = p - 1;
                    _tagScrollY = 0f;
                }
                return true;
            }
            if (vk == Win32.VK_LEFT)
            {
                if (_tagFocusField == 0) _tagNewCaret = Math.Max(0, _tagNewCaret - 1);
                else if (_tagFocusField == 1) _tagSearchCaret = Math.Max(0, _tagSearchCaret - 1);
                else if (_tagGridItems.Count > 0) _tagSelectedIndex = Math.Max(0, _tagSelectedIndex - 1);
                return true;
            }
            if (vk == Win32.VK_RIGHT)
            {
                if (_tagFocusField == 0) _tagNewCaret = Math.Min(_tagNewInput.Length, _tagNewCaret + 1);
                else if (_tagFocusField == 1) _tagSearchCaret = Math.Min(_tagSearchInput.Length, _tagSearchCaret + 1);
                else if (_tagGridItems.Count > 0) _tagSelectedIndex = Math.Min(_tagGridItems.Count - 1, _tagSelectedIndex + 1);
                return true;
            }
            if (vk == Win32.VK_DOWN)
            {
                if (_tagFocusField == 0) _tagFocusField = 1;
                else if (_tagFocusField == 1 && _tagGridItems.Count > 0) { _tagFocusField = 2; _tagSelectedIndex = 0; }
                else if (_tagFocusField == 2 && _tagGridItems.Count > 0)
                {
                    // Move to next wrapped row
                    int curRow = 0;
                    for (int r = 0; r < _tagGridRowStarts.Count; r++)
                        if (_tagGridRowStarts[r] <= _tagSelectedIndex) curRow = r;
                    if (curRow + 1 < _tagGridRowStarts.Count)
                    {
                        int col = _tagSelectedIndex - _tagGridRowStarts[curRow];
                        int nextEnd = curRow + 2 < _tagGridRowStarts.Count ? _tagGridRowStarts[curRow + 2] : _tagGridItems.Count;
                        _tagSelectedIndex = Math.Min(_tagGridRowStarts[curRow + 1] + col, nextEnd - 1);
                        if ((curRow + 1) * 28f > _tagScrollY + 110f)
                            _tagScrollY = Math.Min(_tagMaxScrollY, _tagScrollY + 28f);
                    }
                }
                return true;
            }
            if (vk == Win32.VK_UP)
            {
                if (_tagFocusField == 1) _tagFocusField = 0;
                else if (_tagFocusField == 2)
                {
                    int curRow = 0;
                    for (int r = 0; r < _tagGridRowStarts.Count; r++)
                        if (_tagGridRowStarts[r] <= _tagSelectedIndex) curRow = r;
                    if (curRow == 0) _tagFocusField = 1;
                    else
                    {
                        int col = _tagSelectedIndex - _tagGridRowStarts[curRow];
                        int prevStart = _tagGridRowStarts[curRow - 1];
                        int prevEnd = _tagGridRowStarts[curRow];
                        _tagSelectedIndex = Math.Min(prevStart + col, prevEnd - 1);
                        if ((curRow - 1) * 28f < _tagScrollY)
                            _tagScrollY = Math.Max(0f, _tagScrollY - 28f);
                    }
                }
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                if (_tagFocusField == 0)
                {
                    var added = _document.AddTag(_tagNewInput);
                    if (!string.IsNullOrEmpty(added))
                    {
                        _tagRemoving.Remove(added);
                        _tagNewInput = string.Empty;
                        _tagNewCaret = 0;
                    }
                }
                else if (_tagFocusField == 2 && _tagSelectedIndex >= 0 && _tagSelectedIndex < _tagGridItems.Count)
                {
                    var tag = _tagGridItems[_tagSelectedIndex];
                    if (_document.HasTag(tag)) { _tagRemoving.Add(tag); _document.RemoveTag(tag); }
                    else { _tagRemoving.Remove(tag); _document.AddTag(tag); }
                }
                else if (_tagFocusField == 1 && _tagGridItems.Count > 0)
                {
                    var tag = _tagGridItems[0];
                    if (!_document.HasTag(tag)) { _tagRemoving.Remove(tag); _document.AddTag(tag); }
                }
                return true;
            }
            return false;
        }

        if (_editingSyncedBlockId is not null)
        {
            if (vk == Win32.VK_ESCAPE) { _editingSyncedBlockId = null; return true; }
            if (vk == Win32.VK_BACK && _editingSyncedText.Length > 0) { _editingSyncedText = _editingSyncedText[..^1]; return true; }
            if (ctrl && vk == 'V')
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip)) _editingSyncedText += clip.Trim();
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                var b = _document.Blocks.FirstOrDefault(x => x.Id == _editingSyncedBlockId);
                var sid = b?.SyncId ?? string.Empty;
                _document.SyncBlockContent(_editingSyncedBlockId, sid, _editingSyncedText);
                _editingSyncedBlockId = null;
                return true;
            }
            return false;
        }

        if (_linkInputOpen)
        {
            if (vk == Win32.VK_ESCAPE) { _linkInputOpen = false; return true; }
            if (vk == Win32.VK_BACK && _linkUrlInput.Length > 0) { _linkUrlInput = _linkUrlInput[..^1]; return true; }
            if (vk == Win32.VK_RETURN)
            {
                CommitLinkPrompt();
                return true;
            }
            return false;
        }
        if (HandleGridPopoverKeyDown(vk, ctrl, shift)) return true;

        if (_mediaPromptBlockId is not null)
        {
            if (vk == Win32.VK_ESCAPE) { _mediaPromptBlockId = null; return true; }
            if (vk == Win32.VK_BACK && _mediaPromptInput.Length > 0) { _mediaPromptInput = _mediaPromptInput[..^1]; return true; }
            if (ctrl && vk == 'V')
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip)) _mediaPromptInput += clip.Trim();
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                var bId = _mediaPromptBlockId;
                var url = _mediaPromptInput.Trim();
                _mediaPromptBlockId = null;
                if (!string.IsNullOrEmpty(url))
                    CommitMediaUrlPrompt(bId, url);
                return true;
            }
            return false;
        }

        if (_editingCaptionBlockId is not null)
        {
            if (vk == Win32.VK_ESCAPE || vk == Win32.VK_RETURN) { _editingCaptionBlockId = null; return true; }
            if (vk == Win32.VK_BACK && _editingCaptionCaret > 0)
            {
                var capBlock = _document.Blocks.FirstOrDefault(b => b.Id == _editingCaptionBlockId);
                if (capBlock is not null)
                {
                    int pos = Math.Clamp(_editingCaptionCaret, 1, _editingCaptionText.Length);
                    _editingCaptionText = _editingCaptionText.Remove(pos - 1, 1);
                    _editingCaptionCaret = pos - 1;
                    _document.SetBlockText(capBlock, _editingCaptionText);
                }
                return true;
            }
            return false;
        }

        if (!string.IsNullOrEmpty(_editingTableBlockId))
        {
            var tbl = _document.Blocks.FirstOrDefault(b => b.Id == _editingTableBlockId);
            if (vk == Win32.VK_ESCAPE) { _editingTableBlockId = string.Empty; return true; }
            if (vk == Win32.VK_HOME) { _editingCellCaret = 0; return true; }
            if (vk == Win32.VK_END) { _editingCellCaret = _editingCellText.Length; return true; }
            if (vk == Win32.VK_BACK)
            {
                int pos = Math.Clamp(_editingCellCaret, 0, _editingCellText.Length);
                if (pos > 0)
                {
                    _editingCellText = _editingCellText.Remove(pos - 1, 1);
                    _editingCellCaret = pos - 1;
                    _document.SetTableCell(_editingTableBlockId, _editingRowId, _editingColId, _editingCellText);
                }
                return true;
            }
            if (tbl is not null && tbl.TableRows.Count > 0 && tbl.TableColumns.Count > 0)
            {
                int rIdx = -1;
                for (int i = 0; i < tbl.TableRows.Count; i++)
                    if (tbl.TableRows[i].Id == _editingRowId) { rIdx = i; break; }
                int cIdx = -1;
                for (int i = 0; i < tbl.TableColumns.Count; i++)
                    if (tbl.TableColumns[i] == _editingColId) { cIdx = i; break; }
                if (rIdx >= 0 && cIdx >= 0)
                {
                    if (vk == Win32.VK_LEFT)
                    {
                        if (_editingCellCaret > 0) { _editingCellCaret--; return true; }
                        if (cIdx > 0) EnterTableCell(tbl, rIdx, cIdx - 1, toEnd: true);
                        else if (rIdx > 0) EnterTableCell(tbl, rIdx - 1, tbl.TableColumns.Count - 1, toEnd: true);
                        else ExitTableToAdjacentBlock(tbl, -1);
                        return true;
                    }
                    if (vk == Win32.VK_RIGHT)
                    {
                        if (_editingCellCaret < _editingCellText.Length) { _editingCellCaret++; return true; }
                        if (cIdx + 1 < tbl.TableColumns.Count) EnterTableCell(tbl, rIdx, cIdx + 1, toEnd: false);
                        else if (rIdx + 1 < tbl.TableRows.Count) EnterTableCell(tbl, rIdx + 1, 0, toEnd: false);
                        else ExitTableToAdjacentBlock(tbl, 1);
                        return true;
                    }
                    if (vk == Win32.VK_UP)
                    {
                        if (rIdx > 0) EnterTableCell(tbl, rIdx - 1, cIdx, clampCaret: _editingCellCaret);
                        else ExitTableToAdjacentBlock(tbl, -1);
                        return true;
                    }
                    if (vk == Win32.VK_DOWN)
                    {
                        if (rIdx + 1 < tbl.TableRows.Count) EnterTableCell(tbl, rIdx + 1, cIdx, clampCaret: _editingCellCaret);
                        else ExitTableToAdjacentBlock(tbl, 1);
                        return true;
                    }
                    if (vk == Win32.VK_TAB || vk == Win32.VK_RETURN)
                    {
                        if (vk == Win32.VK_RETURN)
                        {
                            if (rIdx + 1 < tbl.TableRows.Count) EnterTableCell(tbl, rIdx + 1, cIdx, toEnd: true);
                            else ExitTableToAdjacentBlock(tbl, 1);
                            return true;
                        }
                        if (shift)
                        {
                            if (cIdx > 0) EnterTableCell(tbl, rIdx, cIdx - 1, toEnd: true);
                            else if (rIdx > 0) EnterTableCell(tbl, rIdx - 1, tbl.TableColumns.Count - 1, toEnd: true);
                            else EnterTableCell(tbl, tbl.TableRows.Count - 1, tbl.TableColumns.Count - 1, toEnd: true);
                        }
                        else
                        {
                            if (cIdx + 1 < tbl.TableColumns.Count) EnterTableCell(tbl, rIdx, cIdx + 1, toEnd: true);
                            else if (rIdx + 1 < tbl.TableRows.Count) EnterTableCell(tbl, rIdx + 1, 0, toEnd: true);
                            else EnterTableCell(tbl, 0, 0, toEnd: true);
                        }
                        return true;
                    }
                }
            }
            if (vk == Win32.VK_RETURN) { _editingTableBlockId = string.Empty; return true; }
            return false;
        }

        var block = _document.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
        if (block is null) return false;

        if (_selectedBlockIds.Count > 0)
        {
            if (vk == Win32.VK_ESCAPE)
            {
                _selectedBlockIds.Clear();
                return true;
            }
            if (vk == Win32.VK_DELETE || vk == Win32.VK_BACK)
            {
                var toDelete = _document.Blocks.Where(b => _selectedBlockIds.Contains(b.Id)).Select(b => b.Id).ToList();
                _document.BeginUndoGroup();
                try
                {
                    foreach (var id in toDelete)
                        _document.DeleteBlock(id);
                }
                finally { _document.EndUndoGroup(); }
                _selectedBlockIds.Clear();
                _focusedBlockId = _document.Blocks.FirstOrDefault()?.Id ?? string.Empty;
                _caretIndex = _selectionAnchor = 0;
                return true;
            }
            if (ctrl && (vk == 'C' || vk == 'X'))
            {
                CopyBlocksRich(_selectedBlockIds.ToList(), cut: vk == 'X');
                return true;
            }
            if (vk == Win32.VK_TAB)
            {
                var toIndent = _document.Blocks.Where(b => _selectedBlockIds.Contains(b.Id)).Select(b => b.Id).ToList();
                _document.BeginUndoGroup();
                try
                {
                    foreach (var id in toIndent)
                        _document.IndentBlock(id, shift ? -1 : 1);
                }
                finally { _document.EndUndoGroup(); }
                return true;
            }
        }

        if (_slashMenuOpen)
        {
            if (vk == Win32.VK_ESCAPE) { _slashMenuOpen = false; return true; }
            if (vk == Win32.VK_UP || vk == Win32.VK_DOWN)
            {
                _commandMenu.Move(vk == Win32.VK_UP ? -1 : 1);
                if (_commandMenu.SelectedItem is { } sel)
                {
                    var idx = _commandMenu.Items.IndexOf(sel);
                    if (idx >= 0)
                    {
                        if (idx < _slashScrollOffset) _slashScrollOffset = idx;
                        else if (idx >= _slashScrollOffset + 8) _slashScrollOffset = idx - 7;
                    }
                }
                return true;
            }
            if (vk == Win32.VK_RETURN && _commandMenu.SelectedItem is { } item)
            {
                ApplyCommandMenuItem(item);
                return true;
            }
        }

        if (_mentionOpen && _mentionMatches.Count > 0)
        {
            if (vk == Win32.VK_ESCAPE) { _mentionOpen = false; return true; }
            if (vk == Win32.VK_UP) { _mentionSelected = (_mentionSelected - 1 + _mentionMatches.Count) % _mentionMatches.Count; return true; }
            if (vk == Win32.VK_DOWN) { _mentionSelected = (_mentionSelected + 1) % _mentionMatches.Count; return true; }
            if (vk == Win32.VK_RETURN) { ApplyMention(_mentionMatches[_mentionSelected]); return true; }
        }

        if (_linkMenuOpen && _linkMatches.Count > 0)
        {
            if (vk == Win32.VK_ESCAPE) { _linkMenuOpen = false; return true; }
            if (vk == Win32.VK_UP) { _linkSelectedIndex = (_linkSelectedIndex - 1 + _linkMatches.Count) % _linkMatches.Count; return true; }
            if (vk == Win32.VK_DOWN) { _linkSelectedIndex = (_linkSelectedIndex + 1) % _linkMatches.Count; return true; }
            if (vk == Win32.VK_RETURN) { ApplyWikiLink(_linkMatches[_linkSelectedIndex]); return true; }
        }

        if (ctrl && vk == 'K') { OpenLinkPrompt(); return true; }
        if (ctrl && shift && vk == Win32.VK_Z) { _document.Redo(); return true; }
        if (ctrl && vk == Win32.VK_Z) { _document.Undo(); return true; }
        if (ctrl && vk == 'Y') { _document.Redo(); return true; }
        if (ctrl && vk == 'F') { OpenFindBar(replaceMode: false); return true; }
        if (ctrl && (vk == Win32.VK_BACK || vk == 'H')) { OpenFindBar(replaceMode: true); return true; }
        if (ctrl && vk == 'G' && _findOpen) { FindNext(); return true; }
        if (ctrl && vk == 'A') { HandleSelectAll(block); return true; }
        if (ctrl && vk == 'B') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "bold"); return true; }
        if (ctrl && vk == 'I') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "italic"); return true; }
        if (ctrl && vk == 'U') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "underline"); return true; }
        if (ctrl && vk == 'E') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "code"); return true; }
        if (vk == Win32.VK_ESCAPE && (HasSelection || HasCrossBlockSelection)) { _selectionAnchorBlockId = null; _selectionAnchor = _caretIndex; return true; }
        if (ctrl && vk == 'C' && (HasSelection || HasCrossBlockSelection)) { CopyTextSelectionRich(); return true; }
        if (ctrl && vk == 'X' && (HasSelection || HasCrossBlockSelection)) { CutTextSelectionRich(); return true; }
        if (ctrl && vk == 'V') { PasteRich(); return true; }

        if (vk == Win32.VK_TAB) { _document.IndentBlock(block.Id, shift ? -1 : 1); return true; }

        if (vk == Win32.VK_BACK)
        {
            if (DeleteSelectionIfAny(block)) return true;
            if (_caretIndex < 0)
            {
                var prefix = FocusedSyntaxPrefix(block);
                var fullPos = prefix.Length + _caretIndex;
                if (fullPos > 0)
                {
                    var fullLine = prefix + block.Text;
                    ApplyPrefixEdit(block, fullLine.Remove(fullPos - 1, 1), fullPos - 1);
                    return true;
                }
            }
            if (_caretIndex > 0 && block.Text.Length > 0)
            {
                var pos = Math.Clamp(_caretIndex, 1, block.Text.Length);
                _document.SetBlockText(block, block.Text.Remove(pos - 1, 1), coalesce: true);
                _caretIndex = _selectionAnchor = pos - 1;
            }
            else
            {
                var idx = _document.Blocks.IndexOf(block);
                var prev = idx > 0 ? _document.Blocks[idx - 1] : null;
                var prevLen = prev?.Text.Length ?? 0;
                _document.HandleBackspace(block, 0);
                if (!_document.Blocks.Contains(block) && prev is not null && _document.Blocks.Contains(prev))
                {
                    _focusedBlockId = prev.Id;
                    _caretIndex = _selectionAnchor = prevLen;
                }
            }
            return true;
        }

        if (vk == Win32.VK_DELETE)
        {
            if (DeleteSelectionIfAny(block)) return true;
            if (_caretIndex < 0)
            {
                var prefix = FocusedSyntaxPrefix(block);
                var fullPos = prefix.Length + _caretIndex;
                var fullLine = prefix + block.Text;
                if (fullPos >= 0 && fullPos < fullLine.Length)
                    ApplyPrefixEdit(block, fullLine.Remove(fullPos, 1), fullPos);
                return true;
            }
            if (_caretIndex < block.Text.Length)
                _document.SetBlockText(block, block.Text.Remove(_caretIndex, 1), coalesce: true);
            return true;
        }

        if (vk == Win32.VK_RETURN)
        {
            if (block.Type == "code" && !ctrl)
            {
                InsertNewlineAtCaret(block);
                return true;
            }
            if (shift && block.Type != "code")
            {
                InsertNewlineAtCaret(block);
                return true;
            }
            if (block.Text.Length == 0 && block.Type is "bullet" or "numberedList" or "todo" or "toggle")
            {
                _document.SetBlockType(block.Id, "paragraph", 0);
                _caretIndex = _selectionAnchor = 0;
                return true;
            }
            _document.SplitBlock(block.Id, Math.Clamp(_caretIndex, 0, block.Text.Length));
            if (_document.LastInsertedBlockId.Length > 0)
            {
                _focusedBlockId = _document.LastInsertedBlockId;
                _caretIndex = _selectionAnchor = 0;
                _selectionAnchorBlockId = _focusedBlockId;
            }
            return true;
        }

        if (ctrl && vk == Win32.VK_LEFT)
        {
            var jumped = TextUtil.JumpWordLeft(block.Text, Math.Clamp(_caretIndex, 0, block.Text.Length));
            _caretIndex = Math.Clamp(jumped, -FocusedSyntaxPrefix(block).Length, block.Text.Length);
            if (!shift) _selectionAnchor = _caretIndex;
            return true;
        }
        if (ctrl && vk == Win32.VK_RIGHT)
        {
            var jumped = TextUtil.JumpWordRight(block.Text, Math.Clamp(_caretIndex, 0, block.Text.Length));
            _caretIndex = Math.Clamp(jumped, -FocusedSyntaxPrefix(block).Length, block.Text.Length);
            if (!shift) _selectionAnchor = _caretIndex;
            return true;
        }
        if (vk == Win32.VK_LEFT)
        {
            var minPos = -FocusedSyntaxPrefix(block).Length;
            if (_caretIndex > minPos)
            {
                _caretIndex--;
                if (!shift) _selectionAnchor = _caretIndex;
            }
            else
            {
                var idx = _document.Blocks.IndexOf(block);
                for (var j = idx - 1; j >= 0; --j)
                {
                    var target = _document.Blocks[j];
                    if (target.Type == "table" && target.TableRows.Count > 0 && target.TableColumns.Count > 0)
                    {
                        EnterTableCell(target, target.TableRows.Count - 1, target.TableColumns.Count - 1, toEnd: true);
                        _selectionAnchorBlockId = null;
                        break;
                    }
                    if (!target.IsEditable) continue;
                    if (shift) BeginCrossSelectionIfNeeded(); else _selectionAnchorBlockId = null;
                    _focusedBlockId = target.Id;
                    _caretIndex = target.Text.Length;
                    if (!shift) _selectionAnchor = _caretIndex;
                    break;
                }
            }
            return true;
        }
        if (vk == Win32.VK_RIGHT)
        {
            if (_caretIndex < block.Text.Length)
            {
                _caretIndex++;
                if (!shift) _selectionAnchor = _caretIndex;
            }
            else
            {
                var idx = _document.Blocks.IndexOf(block);
                for (var j = idx + 1; j < _document.Blocks.Count; ++j)
                {
                    var target = _document.Blocks[j];
                    if (target.Type == "table" && target.TableRows.Count > 0 && target.TableColumns.Count > 0)
                    {
                        EnterTableCell(target, 0, 0, toEnd: false);
                        _selectionAnchorBlockId = null;
                        break;
                    }
                    if (!target.IsEditable) continue;
                    if (shift) BeginCrossSelectionIfNeeded(); else _selectionAnchorBlockId = null;
                    _focusedBlockId = target.Id;
                    _caretIndex = -FocusedSyntaxPrefix(target).Length;
                    if (!shift) _selectionAnchor = _caretIndex;
                    break;
                }
            }
            return true;
        }
        if (ctrl && vk == Win32.VK_HOME) { JumpToDocumentEdge(first: true, extend: shift); return true; }
        if (ctrl && vk == Win32.VK_END) { JumpToDocumentEdge(first: false, extend: shift); return true; }
        if (vk == Win32.VK_HOME) { _caretIndex = -FocusedSyntaxPrefix(block).Length; if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk == Win32.VK_END) { _caretIndex = block.Text.Length; if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk is Win32.VK_PRIOR or Win32.VK_NEXT) { PageJump(vk == Win32.VK_NEXT ? 1 : -1, shift); return true; }
        if (vk is Win32.VK_UP or Win32.VK_DOWN)
        {
            int dir = vk == Win32.VK_UP ? -1 : 1;
            var altHeld = (Win32.GetKeyState(Win32.VK_MENU) & 0x8000) != 0;
            if (altHeld) { MoveFocusedBlockSibling(dir); return true; }
            if (ctrl && shift) { JumpToDocumentEdge(first: dir < 0, extend: true); return true; }
            if (shift) BeginCrossSelectionIfNeeded(); else _selectionAnchorBlockId = null;
            if (block.Type == "code" && block.Text.Contains('\n') && _caretIndex >= 0
                && TryMoveWithinMultiline(block, dir, shift)) return true;
            var idx = _document.Blocks.IndexOf(block);
            for (var j = idx + dir; j >= 0 && j < _document.Blocks.Count; j += dir)
            {
                var target = _document.Blocks[j];
                if (target.Type == "table" && target.TableRows.Count > 0 && target.TableColumns.Count > 0)
                {
                    int rowIdx = dir > 0 ? 0 : target.TableRows.Count - 1;
                    EnterTableCell(target, rowIdx, 0, clampCaret: _caretIndex);
                    _selectionAnchorBlockId = null;
                    break;
                }
                if (!target.IsEditable) continue;
                _focusedBlockId = target.Id;
                _caretIndex = Math.Clamp(_caretIndex, -FocusedSyntaxPrefix(target).Length, target.Text.Length);
                if (!shift) _selectionAnchor = _caretIndex;
                break;
            }
            return true;
        }

        return false;
    }

    private void CommitMediaUrlPrompt(string blockId, string url)
    {
        if (_document is null) return;
        var block = _document.Blocks.FirstOrDefault(b => b.Id == blockId);
        if (block is null) return;
        if (block.Type == "image")
        {
            _document.SetImageSource(blockId, url);
            return;
        }
        _document.SetBlockMetadata(blockId, "url", url);
        _document.SetBlockMetadata(blockId, "title", url);
        if (block.Type is "bookmark" or "embed")
        {
            _ = MediaAsyncHelpers.FetchAndApplyBookmarkAsync(_document, blockId, url, SynchronizationContext.Current);
        }
    }

    private void EnterTableCell(BlockViewModel tbl, int rowIdx, int colIdx, bool toEnd = false, int? clampCaret = null)
    {
        var row = tbl.TableRows[rowIdx];
        var colId = tbl.TableColumns[colIdx];
        _focusedBlockId = tbl.Id;
        _editingTableBlockId = tbl.Id;
        _editingRowId = row.Id;
        _editingColId = colId;
        _editingCellText = row.Cells.FirstOrDefault(cc => cc.ColumnId == colId)?.Text ?? string.Empty;
        _editingCellCaret = clampCaret.HasValue
            ? Math.Clamp(clampCaret.Value, 0, _editingCellText.Length)
            : (toEnd ? _editingCellText.Length : 0);
    }

    private void ExitTableToAdjacentBlock(BlockViewModel tbl, int dir)
    {
        _editingTableBlockId = string.Empty;
        if (_document is null) return;
        var idx = _document.Blocks.IndexOf(tbl);
        for (var j = idx + dir; j >= 0 && j < _document.Blocks.Count; j += dir)
        {
            var target = _document.Blocks[j];
            if (target.Type == "table" && target.TableRows.Count > 0 && target.TableColumns.Count > 0)
            {
                EnterTableCell(target, dir > 0 ? 0 : target.TableRows.Count - 1, 0, toEnd: dir < 0);
                return;
            }
            if (!target.IsEditable) continue;
            _focusedBlockId = target.Id;
            _caretIndex = _selectionAnchor = dir > 0 ? -FocusedSyntaxPrefix(target).Length : target.Text.Length;
            return;
        }
    }
}
