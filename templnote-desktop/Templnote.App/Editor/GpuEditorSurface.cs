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
public sealed unsafe class GpuEditorSurface : IDisposable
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
        bool IsDark,
        uint AccentRgb,
        nint Layout);

    private sealed record CachedBlockHeight(
        float Width,
        string Text,
        bool Focused,
        string Font,
        float FontSize,
        float Height);

    private readonly List<BlockHitBox> _blockHitBoxes = new();
    private readonly Dictionary<string, CachedBlockHeight> _heightCache = new(StringComparer.Ordinal);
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

    // Table cell editing state
    private string _editingTableBlockId = string.Empty;
    private string _editingRowId = string.Empty;
    private string _editingColId = string.Empty;
    private string _editingCellText = string.Empty;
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

    // Drag-to-reorder state
    private string? _draggingBlockId;
    private float _dragPointerY;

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
        GpuDraw.PushClip(gpu, bounds);
        try
        {
            RenderCore(gpu, cache, icons, images, bounds, theme, isActivePane);
        }
        finally
        {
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

        var paperWidth = Math.Min((float)_document.EditorWidth, Math.Max(40f, bounds.Width - 16f));
        var paperX = bounds.X + (bounds.Width - paperWidth) * 0.5f;
        var y = bounds.Y + 28f - _scrollY;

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

        for (var docIndex = 0; docIndex < _document.Blocks.Count; docIndex++)
        {
            var block = _document.Blocks[docIndex];
            var fontSize = (float)block.FontSize;
            var isBold = block.IsBold;
            var fontName = block.FontFamily;
            var indent = (float)block.BlockIndent;
            var textX = paperX + 40f + indent;
            var textW = Math.Max(20f, paperWidth - 52f - indent);

            // Handle specialized structural blocks (table, image, columns)
            if (block.Type == "table")
            {
                if (_heightCache.TryGetValue(block.Id, out var tc) && Math.Abs(tc.Width - textW) < 0.5f &&
                    (y + tc.Height < viewTop - overscan || y > viewBottom + overscan))
                {
                    y += tc.Height + (float)block.BlockSpacing;
                    continue;
                }
                var tableH = RenderTableBlock(gpu, cache, block, textX, y, textW, theme);
                var tableRowRect = new GpuRect(paperX + 8f, y, paperWidth - 16f, tableH);
                _blockHitBoxes.Add(new BlockHitBox(block, new GpuRect(textX, y, textW, tableH), tableRowRect, 0, fontSize, docIndex));
                _heightCache[block.Id] = new CachedBlockHeight(textW, block.Text, false, fontName, fontSize, tableH);
                y += tableH + (float)block.BlockSpacing;
                continue;
            }
            if (block.Type == "image")
            {
                if (_heightCache.TryGetValue(block.Id, out var ic) && Math.Abs(ic.Width - textW) < 0.5f &&
                    (y + ic.Height < viewTop - overscan || y > viewBottom + overscan))
                {
                    y += ic.Height + (float)block.BlockSpacing;
                    continue;
                }
                var imgH = RenderImageBlock(gpu, cache, images, block, textX, y, textW, theme);
                var imgRowRect = new GpuRect(paperX + 8f, y, paperWidth - 16f, imgH);
                _blockHitBoxes.Add(new BlockHitBox(block, new GpuRect(textX, y, textW, imgH), imgRowRect, 0, fontSize, docIndex));
                _heightCache[block.Id] = new CachedBlockHeight(textW, block.Text, false, fontName, fontSize, imgH);
                y += imgH + (float)block.BlockSpacing;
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
                knownH = EstimateBlockHeight(block.Text, textW, fontSize);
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

                // Gutter drag handle & focus pill anchored to fixed left gutter (paperX)
                if (block.Id == _focusedBlockId)
                {
                    focusedBlockRect = textRect;
                    var gripRect = new GpuRect(paperX + 8f, y + 3f, 16f, 18f);
                    icons.DrawIcon("ic_fluent_re_order_dots_vertical_16_regular.svg", gripRect.X, gripRect.Y, 14f, theme.TextMuted);
                    _dragHandles.Add((gripRect, block.Id));
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(paperX + 26f, y + 4f, 3f, textH - 8f), 1.5f, theme.Accent);
                }

                if (block.Type is "code" or "math" or "diagram" or "chart" or "frontmatter")
                {
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.CodeBackground);
                    GpuDraw.DrawRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.Border);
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
                }
                else if (block.Type == "callout")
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
                    GpuDraw.DrawText(gpu, cache, "•", new GpuRect(textX - 14f, y, 14f, textH), theme.TextSecondary, fontSize, fontName);
                }
                else if (block.Type == "numberedList" && !isFocused)
                {
                    GpuDraw.DrawText(gpu, cache, block.DisplayMarker, new GpuRect(textX - 16f, y, 16f, textH), theme.TextSecondary, fontSize, fontName);
                }
                else if (block.Type == "todo")
                {
                    if (!isFocused)
                    {
                        var boxRect = new GpuRect(textX - 20f, y + 3f, 16f, 16f);
                        var iconName = block.Checked
                            ? "ic_fluent_checkbox_checked_16_regular.svg"
                            : "ic_fluent_checkbox_unchecked_16_regular.svg";
                        var iconColor = block.Checked ? theme.Accent : theme.TextSecondary;
                        icons.DrawIcon(iconName, boxRect.X, boxRect.Y, 16f, iconColor);
                        var b = block;
                        _overlayTargets.Add((boxRect, () => _document.SetChecked(b, !b.Checked)));
                    }
                }
                else if (block.Type == "toggle" && !isFocused)
                {
                    var togRect = new GpuRect(textX - 20f, y + 2f, 16f, 16f);
                    GpuDraw.DrawText(gpu, cache, block.IsCollapsed ? "▸" : "▾", togRect, theme.TextSecondary, 13f);
                    var b = block;
                    _overlayTargets.Add((togRect, () => _document.ToggleCollapsed(b.Id)));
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
                    if (block.ChildOpacity < 0.99)
                        textColor = new GpuColor(textColor.R, textColor.G, textColor.B, (float)block.ChildOpacity);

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
                var screenY = absY - _scrollY;
                if (screenY < bounds.Y + 40f || screenY > bounds.Y + bounds.Height - 40f)
                {
                    var desiredY = bounds.Y + bounds.Height * 0.35f;
                    _scrollY = Math.Clamp(absY - desiredY, 0f, _maxScrollY);
                    Program.Motion.SetScroll($"editor.{_instanceId}.scrollY", _scrollY);
                }
            }
        }
        if (MathF.Abs(_scrollY - prevScrollY) > 0.5f)
            Program.Motion.RequestFrame();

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

        if (HasSelection && focusedBlockRect is { } fRect)
            RenderSelectionToolbar(gpu, cache, icons, fRect, caretScreenX, bounds, theme);

        if (_linkInputOpen && focusedBlockRect is { } lRect)
            RenderLinkUrlPrompt(gpu, cache, lRect, bounds, theme);

        if (_slashMenuOpen && _commandMenu.Items.Count > 0)
            RenderSlashMenu(gpu, cache, caretScreenX, caretScreenY, bounds, theme);

        if (_linkMenuOpen && _linkMatches.Count > 0)
            RenderLinkMenu(gpu, cache, caretScreenX, caretScreenY, bounds, theme);

        bool aiThinking = Program.ViewModel.Harness.ActiveSession.IsRunning &&
                          string.Equals(_document.DocumentPath, Program.ViewModel.ActiveDocument?.DocumentPath, StringComparison.OrdinalIgnoreCase);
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

        // Rounded outer Notion-style table container
        GpuDraw.FillRoundedRect(gpu, tableRect, 6f, theme.TabActiveBackground);
        if (block.TableRows.Count > 0)
        {
            var hdrRect = new GpuRect(x, y, actualTableW, rowHeights[0]);
            GpuDraw.FillRoundedRect(gpu, hdrRect, 6f, theme.HoverBackground);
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
        var (_, drawnH) = images.DrawAt(block.ImageSource, new GpuRect(x, y, targetW, 360f));
        if (drawnH <= 0)
        {
            drawnH = 60f;
            GpuDraw.FillRoundedRect(gpu, new GpuRect(x, y, targetW, drawnH), 6f, theme.CodeBackground);
            GpuDraw.DrawRoundedRect(gpu, new GpuRect(x, y, targetW, drawnH), 6f, theme.Border);
            GpuDraw.DrawText(gpu, cache, "Click to choose image…", new GpuRect(x + 14f, y + 20f, 200f, 20f), theme.TextSecondary, 12f);
            _overlayTargets.Add((new GpuRect(x, y, targetW, drawnH), () =>
            {
                var picked = Win32.PickImageFile(Program.WindowHandle);
                if (!string.IsNullOrEmpty(picked)) _document?.SetImageSource(block.Id, picked);
            }));
        }
        return drawnH + 8f;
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
        var revHash = new HashCode();
        foreach (var idx in block.Inline.Revealed) revHash.Add(idx);
        var revealedHash = revHash.ToHashCode();
        var accentRgb = (uint)((int)(theme.Accent.R * 255f) << 16 | (int)(theme.Accent.G * 255f) << 8 | (int)(theme.Accent.B * 255f));

        if (_formattedLayoutCache.TryGetValue(block.Id, out var cached) &&
            cached.Layout != 0 &&
            string.Equals(cached.Text, text, StringComparison.Ordinal) &&
            string.Equals(cached.Prefix, prefix, StringComparison.Ordinal) &&
            string.Equals(cached.Font, normFont, StringComparison.Ordinal) &&
            Math.Abs(cached.FontSize - fontSize) < 0.05f &&
            cached.WidthBucket == widthBucket &&
            cached.Bold == isBold &&
            string.Equals(cached.Align, block.Align, StringComparison.Ordinal) &&
            cached.RevealedHash == revealedHash &&
            cached.IsDark == theme.IsDark &&
            cached.AccentRgb == accentRgb)
        {
            return cached.Layout;
        }

        if (cached is not null && cached.Layout != 0)
            DWriteCom.Release(cached.Layout);

        var runs = block.Inline.Runs;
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
            var codeFont = TextLayoutCache.NormalizeFontName(Preferences.Instance.ResolveCodeFont());
            var mathFont = TextLayoutCache.NormalizeFontName(Preferences.Instance.ResolveFontFamily("Serif"));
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
                        DWriteCom.SetFontSize(layout, fontSize * 0.78f, start, len);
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
                }
            }
        }
        _formattedLayoutCache[block.Id] = new CachedFormattedLayout(
            text, prefix, normFont, fontSize, widthBucket, isBold, block.Align, revealedHash, theme.IsDark, accentRgb, layout);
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

    private void RenderSelectionToolbar(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, GpuRect blockRect, float caretX, GpuRect bounds, ThemePalette theme)
    {
        var barW = 374f;
        var barH = 34f;
        var aboveY = blockRect.Y - barH - 8f;
        var targetBarY = aboveY >= bounds.Y + 4f ? aboveY : blockRect.Y + blockRect.Height + 6f;
        var targetBarX = Math.Clamp(caretX - barW * 0.5f, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - barW - 4f));
        var barX = Program.Motion.Damp("editor.selBarX", targetBarX, 16f);
        var barY = Program.Motion.Spring("editor.selBarSpringY", targetBarY, 320f, 18f);
        var barRect = new GpuRect(barX, barY, barW, barH);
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
            _overlayTargets.Add((btnRect, () =>
            {
                if (_document is null) return;
                if (align) _document.SetBlockMetadata(_focusedBlockId, "align", captured);
                else _document.ToggleFormat(_focusedBlockId, SelStart, SelEnd, captured);
            }));
            bx += 32f;
        }

        // Clear Format button
        var clearRect = new GpuRect(bx, barRect.Y + 4f, 28f, 26f);
        var clearHt = Program.Motion.Damp("selbar.clear", clearRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, clearRect, 4f, theme, false, clearHt);
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(clearRect.X + 9f, clearRect.Y + 4f, 14f, 18f), theme.TextSecondary, 13f);
        _overlayTargets.Add((clearRect, () => _document?.ClearBlockFormat(_focusedBlockId, SelStart, SelEnd)));
        bx += 32f;

        // Inline AI Sparkle button
        var aiBtnRect = new GpuRect(bx, barRect.Y + 4f, 28f, 26f);
        var aiHt = Program.Motion.Damp("selbar.ai", aiBtnRect.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, aiBtnRect, 4f, theme, Program.ViewModel.Harness.IsInlineEditOpen, aiHt);
        icons.DrawIcon("ic_fluent_sparkle_16_regular.svg", aiBtnRect.X + 6f, aiBtnRect.Y + 5f, 16f, theme.Accent);
        _overlayTargets.Add((aiBtnRect, () =>
        {
            var sel = string.Empty;
            if (focusedBlock is not null && SelEnd > SelStart && SelEnd <= focusedBlock.Text.Length)
                sel = focusedBlock.Text[SelStart..SelEnd];
            Program.ViewModel.Harness.OpenInlineAi(sel);
        }));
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

    private void RenderSlashMenu(GpuDevice gpu, TextLayoutCache cache, float caretX, float caretY, GpuRect bounds, ThemePalette theme)
    {
        var maxVisible = 8;
        var count = Math.Min(maxVisible, _commandMenu.Items.Count);
        var menuH = count * 28f + 12f;
        var belowY = caretY + 24f;
        var targetMenuY = belowY + menuH <= bounds.Y + bounds.Height - 4f
            ? belowY
            : Math.Max(bounds.Y + 4f, caretY - menuH - 4f);
        var menuY = Program.Motion.Spring("editor.slashMenuSpringY", targetMenuY, 320f, 18f);
        var menuX = Math.Clamp(caretX, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - 224f));
        var menuRect = new GpuRect(menuX, menuY, 220f, menuH);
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
            GpuDraw.DrawText(gpu, cache, item.Label, new GpuRect(rowRect.X + 8f, rowRect.Y + 5f, rowRect.Width - 16f, 18f),
                item.IsHeader ? theme.TextMuted : theme.TextPrimary, 12f, bold: item.IsHeader);
            if (!item.IsHeader)
            {
                var captured = item;
                _overlayTargets.Add((rowRect, () => ApplyCommandMenuItem(captured)));
            }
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
            _document.SetBlockType(block.Id, item.Option.Name, item.Option.HeadingLevel);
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
        foreach (var (rect, blockId) in _dragHandles)
        {
            if (rect.Contains(x, y))
            {
                _draggingBlockId = blockId;
                _dragPointerY = y;
                return true;
            }
        }

        for (int i = _overlayTargets.Count - 1; i >= 0; i--)
        {
            if (_overlayTargets[i].Rect.Contains(x, y))
            {
                _overlayTargets[i].OnClick();
                return true;
            }
        }

        if (IsTypewriterActive)
            CompleteTypewriterReveal();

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

    private float _hoverX = -1f;
    private float _hoverY = -1f;
    private int _lastOverlayHoverIdx = -1;

    public bool OnPointerMove(float x, float y)
    {
        _hoverX = x;
        _hoverY = y;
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
        if (_draggingBlockId is not null)
        {
            _dragPointerY = y;
            return true;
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
        var hb = _blockHitBoxes.FirstOrDefault(b => b.Block.Id == _focusedBlockId);
        if (hb is not null && TryHitTestRawPos(hb, x, y, out var rawPos))
        {
            _caretIndex = rawPos;
            return true;
        }
        return false;
    }

    public void OnPointerUp()
    {
        _resizingTableBlockId = null;
        _resizingColIndex = -1;
        if (_draggingBlockId is not null && _document is not null)
        {
            var dest = _blockHitBoxes.Count > 0 ? _blockHitBoxes[0].DocIndex : 0;
            foreach (var hb in _blockHitBoxes)
            {
                if (_dragPointerY > hb.RowRect.Y + hb.RowRect.Height * 0.5f)
                    dest = hb.DocIndex + 1;
            }
            _document.MoveBlockToParent(_draggingBlockId, string.Empty, dest);
            _draggingBlockId = null;
        }
        _isSelectingText = false;
    }

    public void OnWheel(int delta)
    {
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

        if (_linkInputOpen)
        {
            _linkUrlInput += ch;
            return true;
        }

        if (!string.IsNullOrEmpty(_editingTableBlockId))
        {
            _editingCellText += ch;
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
        if (!HasSelection || _document is null) return false;
        var s = Math.Max(0, SelStart);
        var e = Math.Max(s, SelEnd);
        if (e > s) _document.SetBlockText(block, block.Text.Remove(s, e - s));
        _caretIndex = _selectionAnchor = s;
        return true;
    }

    public bool OnKeyDown(int vk, bool ctrl, bool shift)
    {
        if (_document is null) return false;
        if (IsTypewriterActive) CompleteTypewriterReveal();

        if (_linkInputOpen)
        {
            if (vk == Win32.VK_ESCAPE) { _linkInputOpen = false; return true; }
            if (vk == Win32.VK_BACK && _linkUrlInput.Length > 0) { _linkUrlInput = _linkUrlInput[..^1]; return true; }
            if (vk == Win32.VK_RETURN)
            {
                _document.ApplyLink(_focusedBlockId, SelStart, SelEnd, _linkUrlInput);
                _linkInputOpen = false;
                return true;
            }
            return false;
        }

        if (!string.IsNullOrEmpty(_editingTableBlockId))
        {
            if (vk == Win32.VK_ESCAPE || vk == Win32.VK_RETURN) { _editingTableBlockId = string.Empty; return true; }
            if (vk == Win32.VK_BACK && _editingCellText.Length > 0)
            {
                _editingCellText = _editingCellText[..^1];
                _document.SetTableCell(_editingTableBlockId, _editingRowId, _editingColId, _editingCellText);
                return true;
            }
            if (vk == Win32.VK_ESCAPE)
            {
                _editingTableBlockId = string.Empty;
                return true;
            }
            if (vk == Win32.VK_TAB || vk == Win32.VK_RETURN)
            {
                var tbl = _document.Blocks.FirstOrDefault(b => b.Id == _editingTableBlockId);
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
                        if (vk == Win32.VK_RETURN)
                        {
                            if (rIdx + 1 < tbl.TableRows.Count) rIdx++;
                            else { _editingTableBlockId = string.Empty; return true; }
                        }
                        else if (shift)
                        {
                            cIdx--;
                            if (cIdx < 0) { cIdx = tbl.TableColumns.Count - 1; rIdx = Math.Max(0, rIdx - 1); }
                        }
                        else
                        {
                            cIdx++;
                            if (cIdx >= tbl.TableColumns.Count) { cIdx = 0; rIdx = Math.Min(tbl.TableRows.Count - 1, rIdx + 1); }
                        }
                        var nextRow = tbl.TableRows[rIdx];
                        var nextCol = tbl.TableColumns[cIdx];
                        _editingRowId = nextRow.Id;
                        _editingColId = nextCol;
                        _editingCellText = nextRow.Cells.FirstOrDefault(cc => cc.ColumnId == nextCol)?.Text ?? string.Empty;
                        return true;
                    }
                }
            }
            return false;
        }

        var block = _document.Blocks.FirstOrDefault(b => b.Id == _focusedBlockId);
        if (block is null) return false;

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

        if (_linkMenuOpen && _linkMatches.Count > 0)
        {
            if (vk == Win32.VK_ESCAPE) { _linkMenuOpen = false; return true; }
            if (vk == Win32.VK_UP) { _linkSelectedIndex = (_linkSelectedIndex - 1 + _linkMatches.Count) % _linkMatches.Count; return true; }
            if (vk == Win32.VK_DOWN) { _linkSelectedIndex = (_linkSelectedIndex + 1) % _linkMatches.Count; return true; }
            if (vk == Win32.VK_RETURN) { ApplyWikiLink(_linkMatches[_linkSelectedIndex]); return true; }
        }

        if (ctrl && vk == 'K') { _linkInputOpen = true; _linkUrlInput = string.Empty; return true; }
        if (ctrl && vk == 'Z') { _document.Undo(); return true; }
        if (ctrl && vk == 'Y') { _document.Redo(); return true; }
        if (ctrl && vk == 'A') { _selectionAnchor = 0; _caretIndex = block.Text.Length; return true; }
        if (ctrl && vk == 'B') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "bold"); return true; }
        if (ctrl && vk == 'I') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "italic"); return true; }
        if (ctrl && vk == 'U') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "underline"); return true; }
        if (ctrl && vk == 'E') { _document.ToggleFormat(block.Id, SelStart, SelEnd, "code"); return true; }
        if (vk == Win32.VK_ESCAPE && HasSelection) { _selectionAnchor = _caretIndex; return true; }
        if (ctrl && vk == 'C' && HasSelection)
        {
            var s = Math.Max(0, SelStart);
            var e = Math.Max(s, SelEnd);
            if (e > s) Win32.SetClipboardText(Program.WindowHandle, block.Text[s..e]);
            return true;
        }
        if (ctrl && vk == 'X' && HasSelection)
        {
            var s = Math.Max(0, SelStart);
            var e = Math.Max(s, SelEnd);
            if (e > s)
            {
                Win32.SetClipboardText(Program.WindowHandle, block.Text[s..e]);
                _document.SetBlockText(block, block.Text.Remove(s, e - s));
            }
            _caretIndex = _selectionAnchor = s;
            return true;
        }
        if (ctrl && vk == 'V')
        {
            var clip = Win32.GetClipboardText(Program.WindowHandle);
            if (!string.IsNullOrEmpty(clip))
            {
                var s = Math.Max(0, SelStart);
                var e = Math.Max(s, SelEnd);
                var next = block.Text.Remove(s, e - s).Insert(s, clip);
                _document.SetBlockText(block, next);
                _caretIndex = _selectionAnchor = s + clip.Length;
            }
            return true;
        }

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
            }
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
            else if (!shift)
            {
                var idx = _document.Blocks.IndexOf(block);
                for (var j = idx - 1; j >= 0; --j)
                {
                    if (!_document.Blocks[j].IsEditable) continue;
                    _focusedBlockId = _document.Blocks[j].Id;
                    _caretIndex = _selectionAnchor = _document.Blocks[j].Text.Length;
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
            else if (!shift)
            {
                var idx = _document.Blocks.IndexOf(block);
                for (var j = idx + 1; j < _document.Blocks.Count; ++j)
                {
                    if (!_document.Blocks[j].IsEditable) continue;
                    _focusedBlockId = _document.Blocks[j].Id;
                    _caretIndex = _selectionAnchor = -FocusedSyntaxPrefix(_document.Blocks[j]).Length;
                    break;
                }
            }
            return true;
        }
        if (vk == Win32.VK_HOME) { _caretIndex = -FocusedSyntaxPrefix(block).Length; if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk == Win32.VK_END) { _caretIndex = block.Text.Length; if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk is Win32.VK_UP or Win32.VK_DOWN)
        {
            int dir = vk == Win32.VK_UP ? -1 : 1;
            var idx = _document.Blocks.IndexOf(block);
            for (var j = idx + dir; j >= 0 && j < _document.Blocks.Count; j += dir)
            {
                if (!_document.Blocks[j].IsEditable) continue;
                var target = _document.Blocks[j];
                _focusedBlockId = target.Id;
                _caretIndex = _selectionAnchor = Math.Clamp(_caretIndex, -FocusedSyntaxPrefix(target).Length, target.Text.Length);
                break;
            }
            return true;
        }

        return false;
    }
}
