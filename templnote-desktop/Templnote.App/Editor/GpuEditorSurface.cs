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
        float FontSize);

    private readonly List<BlockHitBox> _blockHitBoxes = new();
    private readonly List<(GpuRect Rect, Action OnClick)> _overlayTargets = new();
    private readonly List<(GpuRect Rect, string BlockId)> _dragHandles = new();
    private readonly CommandMenuViewModel _commandMenu = new();

    private DocumentSessionViewModel? _document;
    private string _focusedBlockId = string.Empty;
    private int _caretIndex;
    private int _selectionAnchor;
    private bool _isSelectingText;
    private float _scrollY;

    // Table cell editing state
    private string _editingTableBlockId = string.Empty;
    private string _editingRowId = string.Empty;
    private string _editingColId = string.Empty;
    private string _editingCellText = string.Empty;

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

    public void Dispose() => ClearHitBoxes();

    private void ClearHitBoxes()
    {
        foreach (var hb in _blockHitBoxes)
            if (hb.Layout != 0) DWriteCom.Release(hb.Layout);
        _blockHitBoxes.Clear();
    }

    public void SetDocument(DocumentSessionViewModel? doc)
    {
        if (ReferenceEquals(_document, doc))
        {
            if (doc is not null && !string.IsNullOrEmpty(doc.PendingFocusId))
                _focusedBlockId = doc.PendingFocusId;
            return;
        }
        _document = doc;
        _scrollY = 0;
        _maxScrollY = 0;
        _slashMenuOpen = false;
        _linkMenuOpen = false;
        _linkInputOpen = false;
        _editingTableBlockId = string.Empty;
        _draggingBlockId = null;
        _focusedBlockId = !string.IsNullOrEmpty(_document?.PendingFocusId)
            ? _document!.PendingFocusId
            : _document?.Blocks.FirstOrDefault()?.Id ?? string.Empty;
        _caretIndex = 0;
        _selectionAnchor = 0;
    }

    private int SelStart => Math.Min(_caretIndex, _selectionAnchor);
    private int SelEnd => Math.Max(_caretIndex, _selectionAnchor);
    private bool HasSelection => _caretIndex != _selectionAnchor;

    public void Render(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache images, GpuRect bounds, ThemePalette theme)
    {
        var clip = new Box2D<float>(bounds.X, bounds.Y, bounds.X + bounds.Width, bounds.Y + bounds.Height);
        gpu.Context->PushAxisAlignedClip(&clip, AntialiasMode.PerPrimitive);
        try
        {
            RenderCore(gpu, cache, icons, images, bounds, theme);
        }
        finally
        {
            gpu.Context->PopAxisAlignedClip();
        }
    }

    private void RenderCore(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, WallpaperCache images, GpuRect bounds, ThemePalette theme)
    {
        GpuDraw.FillRoundedRect(gpu, bounds, 6f, theme.SurfaceBackground);
        GpuDraw.DrawRoundedRect(gpu, bounds, 6f, theme.Border);

        ClearHitBoxes();
        _overlayTargets.Clear();
        _dragHandles.Clear();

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
        float caretScreenX = 0, caretScreenY = 0;

        foreach (var block in _document.Blocks)
        {
            var fontSize = (float)block.FontSize;
            var isBold = block.IsBold;
            var fontName = block.FontFamily;
            var indent = (float)block.BlockIndent;
            var textX = paperX + 40f + indent;
            var textW = Math.Max(20f, paperWidth - 52f - indent);

            // Handle specialized structural blocks (table, image, columns)
            if (block.Type == "table")
            {
                var tableH = RenderTableBlock(gpu, cache, block, textX, y, textW, theme);
                y += tableH + (float)block.BlockSpacing;
                continue;
            }
            if (block.Type == "image")
            {
                var imgH = RenderImageBlock(gpu, cache, images, block, textX, y, textW, theme);
                y += imgH + (float)block.BlockSpacing;
                continue;
            }

            var layout = CreateFormattedLayout(cache, block, fontName, fontSize, textW, isBold);

            float textH = fontSize + 10f;
            if (DWriteCom.GetMetrics(layout, out var metrics) >= 0)
                textH = Math.Max(fontSize + 8f, metrics.Height + 6f);

            var rowRect = new GpuRect(paperX + 8f, y, paperWidth - 16f, textH);
            var textRect = new GpuRect(textX, y, textW, textH);
            _blockHitBoxes.Add(new BlockHitBox(block, textRect, rowRect, layout, fontSize));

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

                if (block.Type is "code" or "math" or "diagram" or "chart")
                {
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.CodeBackground);
                    GpuDraw.DrawRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.Border);
                    if (block.Type != "code")
                        GpuDraw.DrawText(gpu, cache, block.Type.ToUpperInvariant(), new GpuRect(textX + textW - 70f, y, 64f, 16f), theme.TextMuted, 9.5f, bold: true);
                }
                else if (block.Type == "callout")
                {
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(textX - 8f, y - 2f, textW + 16f, textH + 4f), 6f, theme.CalloutBackground);
                    GpuDraw.FillRect(gpu, new GpuRect(textX - 8f, y - 2f, 3f, textH + 4f), theme.Accent);
                }
                else if (block.Type == "quote")
                {
                    GpuDraw.FillRect(gpu, new GpuRect(textX - 8f, y + 2f, 3f, textH - 4f), theme.TextMuted);
                }
                else if (block.Type == "bullet")
                {
                    GpuDraw.DrawText(gpu, cache, "•", new GpuRect(textX - 18f, y, 16f, textH), theme.TextSecondary, fontSize, fontName);
                }
                else if (block.Type == "numberedList")
                {
                    GpuDraw.DrawText(gpu, cache, block.DisplayMarker, new GpuRect(textX - 24f, y, 22f, textH), theme.TextSecondary, fontSize, fontName);
                }
                else if (block.Type == "todo")
                {
                    var boxRect = new GpuRect(textX - 20f, y + 4f, 14f, 14f);
                    if (block.Checked)
                        GpuDraw.FillRoundedRect(gpu, boxRect, 3f, theme.Accent);
                    else
                        GpuDraw.DrawRoundedRect(gpu, boxRect, 3f, theme.TextSecondary, 1.2f);
                    var b = block;
                    _overlayTargets.Add((boxRect, () => _document.SetChecked(b, !b.Checked)));
                }
                else if (block.Type == "toggle")
                {
                    var togRect = new GpuRect(textX - 20f, y + 2f, 16f, 16f);
                    GpuDraw.DrawText(gpu, cache, block.IsCollapsed ? "▸" : "▾", togRect, theme.TextSecondary, 13f);
                    var b = block;
                    _overlayTargets.Add((togRect, () => _document.ToggleCollapsed(b.Id)));
                }

                if (block.Id == _focusedBlockId && HasSelection)
                    DrawSelectionHighlight(gpu, layout, textX, y, textW, (uint)SelStart, (uint)SelEnd, block.Text.Length, theme.SelectionTint);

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

                if (block.Id == _focusedBlockId)
                {
                    var pos = (uint)Math.Clamp(_caretIndex, 0, block.Text.Length);
                    if (DWriteCom.HitTestTextPosition(layout, pos, false, out var cx, out var cy, out var hm) >= 0)
                    {
                        caretScreenX = textX + cx;
                        caretScreenY = y + cy;
                        var drawX = Program.Motion.Damp("editor.caretX", caretScreenX, 22f);
                        var drawY = Program.Motion.Damp("editor.caretY", caretScreenY, 22f);
                        var ch = Math.Max(fontSize + 4f, hm.Height);
                        var pulse = MotionEngine.IsReducedMotion
                            ? 1f
                            : 0.4f + 0.6f * (0.5f + 0.5f * MathF.Cos(Environment.TickCount64 * 0.0045f));
                        var caretColor = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, theme.Accent.A * pulse);
                        GpuDraw.DrawLine(gpu, drawX, drawY, drawX, drawY + ch, caretColor, 1.5f);
                    }
                }
            }

            y += textH + (float)block.BlockSpacing;
        }

        var contentHeight = (y + _scrollY) - (bounds.Y + 28f);
        _maxScrollY = Math.Max(0f, contentHeight - bounds.Height + 120f);
        if (_scrollY > _maxScrollY) _scrollY = _maxScrollY;

        // Drag-to-reorder drop indicator
        if (_draggingBlockId is not null)
        {
            GpuDraw.FillRect(gpu, new GpuRect(paperX + 24f, _dragPointerY, paperWidth - 48f, 2f), theme.Accent);
        }

        if (HasSelection && focusedBlockRect is { } fRect)
            RenderSelectionToolbar(gpu, cache, icons, fRect, caretScreenX, bounds, theme);

        if (_linkInputOpen && focusedBlockRect is { } lRect)
            RenderLinkUrlPrompt(gpu, cache, lRect, theme);

        if (_slashMenuOpen && _commandMenu.Items.Count > 0)
            RenderSlashMenu(gpu, cache, caretScreenX, caretScreenY, bounds, theme);

        if (_linkMenuOpen && _linkMatches.Count > 0)
            RenderLinkMenu(gpu, cache, caretScreenX, caretScreenY, bounds, theme);
    }

    private float RenderTableBlock(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, float x, float y, float w, ThemePalette theme)
    {
        var cols = Math.Max(1, block.TableColumns.Count);
        var colW = Math.Min(180f, w / cols);
        const float rowH = 28f;
        float curY = y;

        foreach (var row in block.TableRows)
        {
            float curX = x;
            foreach (var col in block.TableColumns)
            {
                var cellRect = new GpuRect(curX, curY, colW, rowH);
                var isEditing = _editingTableBlockId == block.Id && _editingRowId == row.Id && _editingColId == col;
                GpuDraw.FillRect(gpu, cellRect, isEditing ? theme.HoverBackground : theme.CodeBackground);
                GpuDraw.DrawRect(gpu, cellRect, isEditing ? theme.Accent : theme.Border, 1f);

                var cell = row.Cells.FirstOrDefault(c => c.ColumnId == col);
                var val = isEditing ? _editingCellText : (cell?.Text ?? string.Empty);
                GpuDraw.DrawText(gpu, cache, val, new GpuRect(cellRect.X + 6f, cellRect.Y + 5f, cellRect.Width - 12f, 18f), theme.TextPrimary, 12f);

                var rId = row.Id;
                var cId = col;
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
            curY += rowH;
        }

        var addRowBtn = new GpuRect(x, curY + 4f, 64f, 22f);
        var addColBtn = new GpuRect(x + 70f, curY + 4f, 64f, 22f);
        GpuDraw.FillRoundedRect(gpu, addRowBtn, 4f, theme.TabActiveBackground);
        GpuDraw.FillRoundedRect(gpu, addColBtn, 4f, theme.TabActiveBackground);
        GpuDraw.DrawText(gpu, cache, "+ Row", new GpuRect(addRowBtn.X + 10f, addRowBtn.Y + 3f, 48f, 16f), theme.TextSecondary, 11f);
        GpuDraw.DrawText(gpu, cache, "+ Col", new GpuRect(addColBtn.X + 12f, addColBtn.Y + 3f, 48f, 16f), theme.TextSecondary, 11f);
        _overlayTargets.Add((addRowBtn, () => _document?.AddTableRow(block.Id)));
        _overlayTargets.Add((addColBtn, () => _document?.AddTableColumn(block.Id)));

        return (curY - y) + 30f;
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

    private nint CreateFormattedLayout(TextLayoutCache cache, BlockViewModel block, string fontName, float fontSize, float maxWidth, bool isBold)
    {
        var text = block.Text;
        var hasSpans = block.Inline.Spans.Count > 0;
        var fmt = cache.GetFormat(fontName, fontSize, isBold, false);
        var layout = cache.CreateLayout(text.Length == 0 ? " " : text, fmt, maxWidth);

        DWriteCom.SetTextAlignment(layout, block.Align switch { "center" => 2, "right" => 1, _ => 0 });

        if (hasSpans)
        {
            var codeFont = TextLayoutCache.NormalizeFontName(Preferences.Instance.ResolveCodeFont());
            foreach (var span in block.Inline.Spans)
            {
                var start = (uint)Math.Clamp(span.RawStart, 0, text.Length);
                var len = (uint)Math.Clamp(span.RawEnd - span.RawStart, 0, text.Length - (int)start);
                if (len == 0) continue;

                switch (span.Format)
                {
                    case "bold": DWriteCom.SetFontWeight(layout, 700, start, len); break;
                    case "italic": DWriteCom.SetFontStyle(layout, 2, start, len); break;
                    case "underline":
                    case "link": DWriteCom.SetUnderline(layout, true, start, len); break;
                    case "strike": DWriteCom.SetStrikethrough(layout, true, start, len); break;
                    case "code": DWriteCom.SetFontFamilyName(layout, codeFont, start, len); break;
                    case "sub":
                    case "sup": DWriteCom.SetFontSize(layout, fontSize * 0.78f, start, len); break;
                }
            }
        }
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
        var barW = 342f;
        var barH = 34f;
        var aboveY = blockRect.Y - barH - 8f;
        var targetBarY = aboveY >= bounds.Y + 4f ? aboveY : blockRect.Y + blockRect.Height + 6f;
        var targetBarX = Math.Clamp(caretX - barW * 0.5f, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - barW - 4f));
        var barX = Program.Motion.Damp("editor.selBarX", targetBarX, 16f);
        var barY = Program.Motion.Spring("editor.selBarSpringY", targetBarY, 320f, 18f);
        var barRect = new GpuRect(barX, barY, barW, barH);
        GpuDraw.FillNeumorphicRaised(gpu, barRect, 6f, theme);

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

            if (isActive)
            {
                GpuDraw.FillNeumorphicInset(gpu, btnRect, 4f, theme);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(btnRect.X + 6f, btnRect.Y + btnRect.Height - 3f, btnRect.Width - 12f, 3f), 1.5f, theme.Accent);
            }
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
        GpuDraw.DrawText(gpu, cache, "×", new GpuRect(clearRect.X + 9f, clearRect.Y + 4f, 14f, 18f), theme.TextSecondary, 13f);
        _overlayTargets.Add((clearRect, () => _document?.ClearBlockFormat(_focusedBlockId, SelStart, SelEnd)));
    }

    private void RenderLinkUrlPrompt(GpuDevice gpu, TextLayoutCache cache, GpuRect blockRect, ThemePalette theme)
    {
        var rect = new GpuRect(blockRect.X, Math.Max(40f, blockRect.Y - 40f), 280f, 30f);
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
        GpuDraw.FillNeumorphicRaised(gpu, menuRect, 6f, theme);

        var start = Math.Clamp(_slashScrollOffset, 0, Math.Max(0, _commandMenu.Items.Count - count));
        for (int i = 0; i < count; i++)
        {
            var item = _commandMenu.Items[start + i];
            var rowRect = new GpuRect(menuRect.X + 6f, menuRect.Y + 6f + i * 28f, menuRect.Width - 12f, 26f);
            if (item.IsSelected)
            {
                var selY = Program.Motion.Damp("editor.slashSelY", rowRect.Y, 22f);
                var selRect = new GpuRect(rowRect.X, selY, rowRect.Width, rowRect.Height);
                GpuDraw.FillNeumorphicInset(gpu, selRect, 4f, theme);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(selRect.X, selRect.Y + 4f, 3f, selRect.Height - 8f), 1.5f, theme.Accent);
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
        GpuDraw.FillNeumorphicRaised(gpu, menuRect, 6f, theme);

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

        foreach (var (rect, onClick) in _overlayTargets)
        {
            if (rect.Contains(x, y))
            {
                onClick();
                return true;
            }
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

                var localX = Math.Max(0f, x - hb.TextRect.X);
                var localY = Math.Max(0f, y - hb.TextRect.Y);
                if (DWriteCom.HitTestPoint(hb.Layout, localX, localY, out var trailing, out _, out var hm) >= 0)
                {
                    var pos = (int)hm.TextPosition + (trailing ? 1 : 0);
                    _caretIndex = _selectionAnchor = Math.Clamp(pos, 0, hb.Block.Text.Length);
                    _isSelectingText = true;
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

    public bool OnPointerMove(float x, float y)
    {
        if (_draggingBlockId is not null)
        {
            _dragPointerY = y;
            return true;
        }
        if (!_isSelectingText) return false;
        var hb = _blockHitBoxes.FirstOrDefault(b => b.Block.Id == _focusedBlockId);
        if (hb is null) return false;
        var localX = Math.Max(0f, x - hb.TextRect.X);
        var localY = Math.Max(0f, y - hb.TextRect.Y);
        if (DWriteCom.HitTestPoint(hb.Layout, localX, localY, out var trailing, out _, out var hm) >= 0)
        {
            var pos = (int)hm.TextPosition + (trailing ? 1 : 0);
            _caretIndex = Math.Clamp(pos, 0, hb.Block.Text.Length);
            return true;
        }
        return false;
    }

    public void OnPointerUp()
    {
        if (_draggingBlockId is not null && _document is not null)
        {
            var dest = 0;
            foreach (var hb in _blockHitBoxes)
            {
                if (_dragPointerY > hb.RowRect.Y + hb.RowRect.Height * 0.5f)
                    dest++;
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
        _scrollY = Math.Clamp(_scrollY - delta * 0.4f, 0f, _maxScrollY);
    }

    public bool OnChar(char ch)
    {
        if (_document is null || char.IsControl(ch)) return false;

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

        var s = SelStart;
        var e = SelEnd;
        var next = block.Text.Remove(s, e - s).Insert(s, ch.ToString());
        _caretIndex = _selectionAnchor = s + 1;

        if (ch == ' ' && _document.AutoFormatBlock(block, next))
        {
            _caretIndex = _selectionAnchor = block.Text.Length;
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
            var query = next[Math.Min(_slashStartPos + 1, next.Length).._caretIndex];
            _commandMenu.Query = query;
        }

        UpdateWikiLinkPopup(next);
        return true;
    }

    private void UpdateWikiLinkPopup(string text)
    {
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

    public bool OnKeyDown(int vk, bool ctrl, bool shift)
    {
        if (_document is null) return false;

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
        if (ctrl && vk == 'C' && HasSelection) { Win32.SetClipboardText(Program.WindowHandle, block.Text[SelStart..SelEnd]); return true; }
        if (ctrl && vk == 'X' && HasSelection)
        {
            Win32.SetClipboardText(Program.WindowHandle, block.Text[SelStart..SelEnd]);
            var s = SelStart;
            _document.SetBlockText(block, block.Text.Remove(s, SelEnd - s));
            _caretIndex = _selectionAnchor = s;
            return true;
        }
        if (ctrl && vk == 'V')
        {
            var clip = Win32.GetClipboardText(Program.WindowHandle);
            if (!string.IsNullOrEmpty(clip))
            {
                var s = SelStart;
                var next = block.Text.Remove(s, SelEnd - s).Insert(s, clip);
                _document.SetBlockText(block, next);
                _caretIndex = _selectionAnchor = s + clip.Length;
            }
            return true;
        }

        if (vk == Win32.VK_TAB) { _document.IndentBlock(block.Id, shift ? -1 : 1); return true; }

        if (vk == Win32.VK_BACK)
        {
            if (HasSelection)
            {
                var s = SelStart;
                _document.SetBlockText(block, block.Text.Remove(s, SelEnd - s));
                _caretIndex = _selectionAnchor = s;
                return true;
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
                if (prev is not null && _document.Blocks.Contains(prev))
                {
                    _focusedBlockId = prev.Id;
                    _caretIndex = _selectionAnchor = prevLen;
                }
            }
            return true;
        }

        if (vk == Win32.VK_DELETE)
        {
            if (HasSelection)
            {
                var s = SelStart;
                _document.SetBlockText(block, block.Text.Remove(s, SelEnd - s));
                _caretIndex = _selectionAnchor = s;
                return true;
            }
            if (_caretIndex < block.Text.Length)
                _document.SetBlockText(block, block.Text.Remove(_caretIndex, 1), coalesce: true);
            return true;
        }

        if (vk == Win32.VK_RETURN)
        {
            _document.SplitBlock(block.Id, Math.Clamp(_caretIndex, 0, block.Text.Length));
            if (_document.LastInsertedBlockId.Length > 0)
            {
                _focusedBlockId = _document.LastInsertedBlockId;
                _caretIndex = _selectionAnchor = 0;
            }
            return true;
        }

        if (vk == Win32.VK_LEFT) { _caretIndex = Math.Max(0, _caretIndex - 1); if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk == Win32.VK_RIGHT) { _caretIndex = Math.Min(block.Text.Length, _caretIndex + 1); if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk == Win32.VK_HOME) { _caretIndex = 0; if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk == Win32.VK_END) { _caretIndex = block.Text.Length; if (!shift) _selectionAnchor = _caretIndex; return true; }
        if (vk == Win32.VK_UP)
        {
            var idx = _document.Blocks.IndexOf(block);
            if (idx > 0)
            {
                var prev = _document.Blocks[idx - 1];
                _focusedBlockId = prev.Id;
                _caretIndex = _selectionAnchor = Math.Min(_caretIndex, prev.Text.Length);
            }
            return true;
        }
        if (vk == Win32.VK_DOWN)
        {
            var idx = _document.Blocks.IndexOf(block);
            if (idx >= 0 && idx + 1 < _document.Blocks.Count)
            {
                var next = _document.Blocks[idx + 1];
                _focusedBlockId = next.Id;
                _caretIndex = _selectionAnchor = Math.Min(_caretIndex, next.Text.Length);
            }
            return true;
        }

        return false;
    }
}
