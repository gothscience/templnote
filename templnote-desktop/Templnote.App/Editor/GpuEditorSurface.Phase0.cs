using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Engine;

namespace Templnote.App.Editor;

/// <summary>
/// Phase-0 editor subsystems: block handle menu, find &amp; replace bar,
/// block comments, rich clipboard, cross-block text selection, drag-into-
/// container, URL autolinking, code line numbers, spellcheck squiggles, and
/// the UI-Automation host surface. Keyboard/render hooks live in
/// GpuEditorSurface.cs; pure logic is in the engine/Core layers.
/// </summary>
public sealed unsafe partial class GpuEditorSurface
{
    private const int AutomationWakeMessage = 0x8337; // WM_APP + 0x337

    // ---- Cross-block text selection (anchor stays in the origin block) ----
    private string? _selectionAnchorBlockId;
    private string? _anchorStampBlockId;
    private int _anchorStampIndex;

    private bool HasCrossBlockSelection
    {
        get
        {
            if (_selectionAnchorBlockId is null || _selectionAnchorBlockId == _focusedBlockId) return false;
            if (!string.Equals(_anchorStampBlockId, _selectionAnchorBlockId, StringComparison.Ordinal)) return false;
            if (_anchorStampIndex != _selectionAnchor) return false;
            return _document?.Blocks.Any(b => b.Id == _selectionAnchorBlockId) == true;
        }
    }

    private BlockViewModel? BlockById(string id)
        => _document?.Blocks.FirstOrDefault(b => b.Id == id);

    private void BeginCrossSelectionIfNeeded()
    {
        if (_selectionAnchorBlockId is null || _selectionAnchorBlockId == _focusedBlockId)
        {
            _selectionAnchorBlockId = _focusedBlockId;
            _anchorStampBlockId = _focusedBlockId;
            _anchorStampIndex = _selectionAnchor;
        }
    }

    private void FocusBlock(string id, int caret)
    {
        _focusedBlockId = id;
        _caretIndex = _selectionAnchor = caret;
        _selectionAnchorBlockId = id;
        _anchorStampBlockId = id;
        _anchorStampIndex = caret;
        _scrollToFocusedBlock = true;
    }

    /// <summary>Ordered (blockId, rawStart, rawEnd) segments covered by the
    /// current text selection, including cross-block selections.</summary>
    private List<(string Id, int Start, int End)> SelectionSegments()
    {
        var result = new List<(string, int, int)>();
        if (_document is null) return result;
        var blocks = _document.Blocks.ToList();
        int IndexOf(string id) => blocks.FindIndex(b => b.Id == id);

        if (!HasCrossBlockSelection)
        {
            if (HasSelection)
            {
                var block = BlockById(_focusedBlockId);
                if (block is not null)
                {
                    result.Add((block.Id,
                        Math.Clamp(SelStart, 0, block.Text.Length),
                        Math.Clamp(SelEnd, 0, block.Text.Length)));
                }
            }
            return result;
        }

        var anchorIndex = IndexOf(_selectionAnchorBlockId!);
        var focusIndex = IndexOf(_focusedBlockId);
        if (anchorIndex < 0 || focusIndex < 0) return result;
        var lo = Math.Min(anchorIndex, focusIndex);
        var hi = Math.Max(anchorIndex, focusIndex);
        for (var i = lo; i <= hi; ++i)
        {
            var block = blocks[i];
            int s, e;
            if (i == anchorIndex && i == focusIndex) { s = SelStart; e = SelEnd; }
            else if (i == anchorIndex)
            {
                if (anchorIndex < focusIndex) { s = _selectionAnchor; e = block.Text.Length; }
                else { s = 0; e = _selectionAnchor; }
            }
            else if (i == focusIndex)
            {
                if (anchorIndex < focusIndex) { s = 0; e = _caretIndex; }
                else { s = _caretIndex; e = block.Text.Length; }
            }
            else { s = 0; e = block.Text.Length; }
            result.Add((block.Id,
                Math.Clamp(Math.Min(s, e), 0, block.Text.Length),
                Math.Clamp(Math.Max(s, e), 0, block.Text.Length)));
        }
        return result;
    }

    private bool DeleteSelectionWithCrossBlock()
    {
        if (!HasCrossBlockSelection || _document is null) return false;
        var segments = SelectionSegments();
        if (segments.Count == 0) return false;
        var first = BlockById(segments[0].Id);
        var last = BlockById(segments[^1].Id);
        if (first is null || last is null) return false;

        var newText = first.Text[..segments[0].Start] + last.Text[segments[^1].End..];
        var caret = segments[0].Start;
        _document.BeginUndoGroup();
        try
        {
            _document.SetBlockText(first, newText);
            for (var i = 1; i < segments.Count - 1; ++i)
                _document.RemoveBlock(segments[i].Id);
            if (!string.Equals(last.Id, first.Id, StringComparison.Ordinal))
                _document.RemoveBlock(last.Id);
        }
        finally { _document.EndUndoGroup(); }

        _selectionAnchorBlockId = null;
        _focusedBlockId = first.Id;
        _caretIndex = _selectionAnchor = caret;
        return true;
    }

    // ---- Keyboard: block menu / find bar / comment composer captures ----

    private bool HandleBlockMenuKey(int vk, bool ctrl, bool shift)
    {
        if (!_blockMenuOpen) return false;

        if (_colorOpen)
        {
            switch (vk)
            {
                case Win32.VK_ESCAPE:
                case Win32.VK_LEFT:
                    _colorOpen = false;
                    CancelColorPreview();
                    return true;
                case Win32.VK_UP:
                    MoveColorSelection(-1);
                    return true;
                case Win32.VK_DOWN:
                    MoveColorSelection(1);
                    return true;
                case Win32.VK_PRIOR:
                    MoveColorSelection(-8);
                    return true;
                case Win32.VK_NEXT:
                    MoveColorSelection(8);
                    return true;
                case Win32.VK_HOME:
                    _colorSelected = 0;
                    PreviewColorRow(0);
                    return true;
                case Win32.VK_END:
                    _colorSelected = ColorRows.Length - 1;
                    PreviewColorRow(_colorSelected);
                    return true;
                case Win32.VK_RETURN:
                    CommitColorSelection();
                    return true;
                default:
                    return true;
            }
        }

        if (_turnIntoOpen)
        {
            switch (vk)
            {
                case Win32.VK_ESCAPE:
                case Win32.VK_LEFT:
                    _turnIntoOpen = false;
                    return true;
                case Win32.VK_UP:
                    MoveTurnIntoSelection(-1);
                    return true;
                case Win32.VK_DOWN:
                    MoveTurnIntoSelection(1);
                    return true;
                case Win32.VK_PRIOR:
                    MoveTurnIntoSelection(-8);
                    return true;
                case Win32.VK_NEXT:
                    MoveTurnIntoSelection(8);
                    return true;
                case Win32.VK_HOME:
                    SelectTurnInto(0);
                    return true;
                case Win32.VK_END:
                    SelectTurnInto(_turnIntoOptions.Count - 1);
                    return true;
                case Win32.VK_RETURN:
                    if (_turnIntoSelected >= 0 && _turnIntoSelected < _turnIntoOptions.Count)
                        ApplyTurnIntoOption(_turnIntoOptions[_turnIntoSelected]);
                    else
                        CloseBlockMenu();
                    return true;
                default:
                    return true;
            }
        }

        switch (vk)
        {
            case Win32.VK_ESCAPE:
                CloseBlockMenu();
                return true;
            case Win32.VK_UP:
                MoveBlockMenuSelection(-1);
                return true;
            case Win32.VK_DOWN:
                MoveBlockMenuSelection(1);
                return true;
            case Win32.VK_PRIOR:
                MoveBlockMenuSelection(-8);
                return true;
            case Win32.VK_NEXT:
                MoveBlockMenuSelection(8);
                return true;
            case Win32.VK_RIGHT:
                if (_blockMenuSelected >= 0 && _blockMenuSelected < _blockMenuItems.Count
                    && _blockMenuItems[_blockMenuSelected].ActionId == "turninto")
                    OpenTurnIntoSubmenu();
                return true;
            case Win32.VK_RETURN:
                if (_blockMenuSelected >= 0 && _blockMenuSelected < _blockMenuItems.Count
                    && !_blockMenuItems[_blockMenuSelected].IsHeader)
                {
                    ApplyBlockMenuItem(_blockMenuItems[_blockMenuSelected]);
                }
                else CloseBlockMenu();
                return true;
            default:
                return true; // modal: swallow everything else
        }
    }

    private bool HandleBlockMenuWheel(int delta)
    {
        if (!_blockMenuOpen) return false;
        if (_colorOpen && _colorRect.Contains(_hoverX, _hoverY)) return true;
        if (_turnIntoOpen && _turnIntoRect.Contains(_hoverX, _hoverY))
        {
            var maxScroll = Math.Max(0, _turnIntoOptions.Count - TurnIntoVisibleRows);
            _turnIntoScroll = Math.Clamp(_turnIntoScroll + (delta > 0 ? -1 : 1), 0, maxScroll);
            return true;
        }
        var mainMax = Math.Max(0, _blockMenuItems.Count - BlockMenuVisibleRows);
        _blockMenuScroll = Math.Clamp(_blockMenuScroll + (delta > 0 ? -1 : 1), 0, mainMax);
        return true;
    }

    private bool HandleFindKey(int vk, bool ctrl, bool shift)
    {
        if (!_findOpen) return false;
        if (ctrl && (vk == Win32.VK_BACK || vk == 'H'))
        {
            _findReplaceMode = !_findReplaceMode;
            if (!_findReplaceMode) _findActiveField = 0;
            _findFieldActive = true;
            return true;
        }
        if (ctrl && vk == 'F')
        {
            _findFieldActive = true;
            _findActiveField = 0;
            return true;
        }
        if (vk == Win32.VK_ESCAPE)
        {
            CloseFindBar();
            return true;
        }
        if (vk == Win32.VK_F3)
        {
            if (shift) FindPrev(); else FindNext();
            return true;
        }
        if (ctrl && vk == 'G')
        {
            if (shift) FindPrev(); else FindNext();
            return true;
        }
        if (!_findFieldActive) return false;

        var replaceField = _findActiveField == 1;
        switch (vk)
        {
            case Win32.VK_RETURN:
                if (replaceField) FindReplaceCurrent(); else FindNext();
                return true;
            case Win32.VK_TAB:
                if (_findReplaceMode) _findActiveField = 1 - _findActiveField;
                return true;
            case Win32.VK_DOWN:
                FindNext();
                return true;
            case Win32.VK_UP:
                FindPrev();
                return true;
            case Win32.VK_LEFT:
                MoveFindCaret(replaceField, -1, shift);
                return true;
            case Win32.VK_RIGHT:
                MoveFindCaret(replaceField, 1, shift);
                return true;
            case Win32.VK_HOME:
                SetFindCaret(replaceField, 0, shift);
                return true;
            case Win32.VK_END:
                SetFindCaret(replaceField, GetFindField(replaceField).Text.Length, shift);
                return true;
            case Win32.VK_BACK:
                FindFieldBackspace(replaceField);
                return true;
            case Win32.VK_DELETE:
                FindFieldDelete(replaceField);
                return true;
            default:
                if (ctrl && vk == 'A')
                {
                    var (text, _, _) = GetFindField(replaceField);
                    SetFindField(replaceField, text, text.Length, 0);
                    return true;
                }
                return true; // swallow other keys while a find field is focused
        }
    }

    private bool HandleCommentComposerKey(int vk, bool ctrl, bool shift)
    {
        if (!_commentComposerOpen) return false;
        switch (vk)
        {
            case Win32.VK_ESCAPE:
                _commentComposerOpen = false;
                return true;
            case Win32.VK_RETURN:
                SubmitComment();
                return true;
            case Win32.VK_BACK:
                if (_commentCaret > 0)
                {
                    _commentText = _commentText.Remove(_commentCaret - 1, 1);
                    --_commentCaret;
                }
                return true;
            case Win32.VK_DELETE:
                if (_commentCaret < _commentText.Length)
                    _commentText = _commentText.Remove(_commentCaret, 1);
                return true;
            case Win32.VK_LEFT:
                _commentCaret = Math.Max(0, _commentCaret - 1);
                return true;
            case Win32.VK_RIGHT:
                _commentCaret = Math.Min(_commentText.Length, _commentCaret + 1);
                return true;
            case Win32.VK_HOME:
                _commentCaret = 0;
                return true;
            case Win32.VK_END:
                _commentCaret = _commentText.Length;
                return true;
            default:
                return true;
        }
    }

    /// <summary>Char routing for Phase-0 inputs. Returns true when consumed.</summary>
    private bool HandlePhase0Char(char ch)
    {
        if (ch == '\n' || ch == '\r') return false;
        if (_blockMenuOpen) return true;
        if (_commentComposerOpen)
        {
            _commentText = _commentText.Insert(_commentCaret, ch.ToString());
            ++_commentCaret;
            return true;
        }
        if (_findOpen && _findFieldActive)
        {
            FindFieldInsertChar(_findActiveField == 1, ch);
            return true;
        }
        if (_selectedBlockIds.Count > 0)
        {
            DeleteSelectedBlocksForTyping();
        }
        return false;
    }

    private void DeleteSelectedBlocksForTyping()
    {
        if (_document is null || _selectedBlockIds.Count == 0) return;
        var list = _document.Blocks.ToList();
        var index = list.FindIndex(b => _selectedBlockIds.Contains(b.Id));
        _document.BeginUndoGroup();
        try
        {
            foreach (var id in _selectedBlockIds.ToList())
                _document.RemoveBlock(id);
        }
        finally { _document.EndUndoGroup(); }
        _selectedBlockIds.Clear();
        var blocks = _document.Blocks;
        _focusedBlockId = blocks.Count == 0
            ? string.Empty
            : blocks[Math.Clamp(index < 0 ? 0 : index, 0, blocks.Count - 1)].Id;
        _caretIndex = _selectionAnchor = 0;
        _selectionAnchorBlockId = _focusedBlockId;
    }

    // ---- Block menu ----

    private const int BlockMenuVisibleRows = 12;

    private bool _blockMenuOpen;
    private string _blockMenuBlockId = string.Empty;
    private GpuRect _blockMenuAnchor;
    private GpuRect _blockMenuRect;
    private int _blockMenuSelected = -1;
    private int _blockMenuScroll;
    private List<BlockMenuItem> _blockMenuItems = new();
    private GpuRect _pendingHandleRect;

    // Turn-into submenu (separate panel beside the block menu, like Notion)
    private bool _turnIntoOpen;
    private List<BlockOption> _turnIntoOptions = new();
    private int _turnIntoSelected = -1;
    private int _turnIntoScroll;
    private GpuRect _turnIntoRect;

    // Block-level color submenus (text color / highlight, live preview)
    private bool _colorOpen;
    private string _colorKind = "text";
    private int _colorSelected;
    private GpuRect _colorRect;
    private bool _colorPreviewActive;
    private string _colorPreviewBlockId = string.Empty;
    private string _colorPreviewTextColor = string.Empty;
    private string _colorPreviewHighlightColor = string.Empty;
    private int _blockMenuHoveredIndex = -1;

    private const int TurnIntoVisibleRows = 14;

    private sealed record BlockMenuItem(string Label, string ActionId, string? Arg, BlockOption? Option, bool IsHeader);

    private void OpenBlockMenu(string blockId, GpuRect anchorRect)
    {
        _blockMenuBlockId = blockId;
        _blockMenuAnchor = anchorRect;
        _blockMenuItems = BuildBlockMenuItems(blockId);
        _blockMenuSelected = _blockMenuItems.FindIndex(i => !i.IsHeader);
        _blockMenuScroll = 0;
        _turnIntoOpen = false;
        _blockMenuOpen = true;
    }

    private void CloseBlockMenu()
    {
        _blockMenuOpen = false;
        _turnIntoOpen = false;
        _colorOpen = false;
        CancelColorPreview();
    }

    private List<BlockMenuItem> BuildBlockMenuItems(string blockId)
    {
        var items = new List<BlockMenuItem>
        {
            new("Turn into", "turninto", null, null, false),
            new("Text color", "textcolor", null, null, false),
            new("Highlight", "highlight", null, null, false),
            new("Duplicate", "duplicate", null, null, false),
            new("Copy link to block", "copylink", null, null, false),
            new("Copy as Markdown", "copymd", null, null, false)
        };
        var threadCount = 0;
        if (_document?.DocumentPath is not null)
            threadCount = CommentStore.ForBlock(null, _document.DocumentPath, blockId).Count;
        items.Add(new(threadCount > 0 ? $"View comments ({threadCount})" : "Comment", "comment", null, null, false));
        items.Add(new("Delete", "delete", null, null, false));

        var focused = BlockById(blockId);
        if (focused is not null && blockId == _focusedBlockId
            && GetMisspelledWordAtCaret(focused) is { } misspelled)
        {
            items.Add(new("Spelling", "header", null, null, true));
            foreach (var suggestion in _spellChecker.Suggest(misspelled.Word).Take(5))
                items.Add(new($"Replace with \u2018{suggestion}\u2019", "spell-replace", suggestion, null, false));
            items.Add(new($"Add \u2018{misspelled.Word}\u2019 to dictionary", "spell-add", misspelled.Word, null, false));
        }

        return items;
    }

    private void MoveBlockMenuSelection(int delta)
    {
        if (_blockMenuItems.Count == 0) return;
        var index = _blockMenuSelected;
        for (var step = 0; step < _blockMenuItems.Count; ++step)
        {
            index = ((index + delta) % _blockMenuItems.Count + _blockMenuItems.Count) % _blockMenuItems.Count;
            if (!_blockMenuItems[index].IsHeader) break;
        }
        _blockMenuSelected = index;
        if (index >= 0)
        {
            if (index < _blockMenuScroll) _blockMenuScroll = index;
            else if (index >= _blockMenuScroll + BlockMenuVisibleRows)
                _blockMenuScroll = index - BlockMenuVisibleRows + 1;
        }
    }

    private void ApplyBlockMenuItem(BlockMenuItem item)
    {
        if (item.ActionId == "turninto")
        {
            OpenTurnIntoSubmenu();
            return;
        }
        if (item.ActionId is "textcolor" or "highlight")
        {
            OpenColorSubmenu(item.ActionId == "textcolor" ? "text" : "highlight");
            return;
        }
        var blockId = _blockMenuBlockId;
        CloseBlockMenu();
        if (_document is null) return;

        switch (item.ActionId)
        {
            case "duplicate":
            {
                var newId = _document.DuplicateBlock(blockId);
                if (newId.Length > 0)
                {
                    var created = BlockById(newId);
                    FocusBlock(newId, created?.Text.Length ?? 0);
                }
                break;
            }
            case "delete":
            {
                var index = _document.Blocks.ToList().FindIndex(b => b.Id == blockId);
                _document.DeleteBlock(blockId);
                var blocks = _document.Blocks;
                _focusedBlockId = blocks.Count == 0
                    ? string.Empty
                    : blocks[Math.Clamp(index < 0 ? 0 : index, 0, blocks.Count - 1)].Id;
                _caretIndex = _selectionAnchor = 0;
                _selectionAnchorBlockId = _focusedBlockId;
                break;
            }
            case "copylink":
            {
                var path = _document.DocumentPath ?? _document.CurrentTitle;
                Win32.SetClipboardText(Program.WindowHandle, $"{path}#{blockId}");
                _document.Status = "Block link copied";
                break;
            }
            case "copymd":
            {
                var doc = _document.Host.Session.Document;
                var arr = new JsonArray();
                foreach (var id in doc.CollectSubtreeIds(blockId))
                {
                    var found = doc.FindBlock(id);
                    if (found is not null) arr.Add(found.ToJson());
                }
                Win32.SetClipboardText(Program.WindowHandle, MarkdownExporter.ToMarkdown(arr));
                _document.Status = "Copied as Markdown";
                break;
            }
            case "comment":
            {
                var threads = _document.DocumentPath is null
                    ? Array.Empty<CommentThread>()
                    : CommentStore.ForBlock(null, _document.DocumentPath, blockId);
                if (threads.Count > 0)
                {
                    OpenCommentsPanel(blockId);
                }
                else
                {
                    var block = BlockById(blockId);
                    var rs = -1;
                    var re = -1;
                    if (block is not null && blockId == _focusedBlockId && HasSelection && !HasCrossBlockSelection)
                    {
                        rs = SelStart;
                        re = SelEnd;
                    }
                    OpenCommentComposer(blockId, rs, re, null);
                }
                break;
            }
            case "spell-replace" when item.Arg is not null:
            {
                var block = BlockById(blockId);
                if (block is not null && GetMisspelledWordAtCaret(block) is { } misspelled)
                {
                    _document.SetBlockText(block,
                        block.Text[..misspelled.RawStart] + item.Arg + block.Text[misspelled.RawEnd..]);
                    _caretIndex = _selectionAnchor = misspelled.RawStart + item.Arg.Length;
                    _spellCache.Remove(blockId);
                }
                break;
            }
            case "spell-add" when item.Arg is not null:
                _spellChecker.AddToDictionary(item.Arg);
                _spellCache.Remove(blockId);
                _document.Status = "Added to dictionary";
                break;
        }
    }

    private List<BlockOption> BuildTurnIntoOptions()
        => BlockCatalog.All.Where(o => o.IsUserSelectable && o.Type != BlockType.Column).ToList();

    private void OpenTurnIntoSubmenu()
    {
        _colorOpen = false;
        CancelColorPreview();
        _turnIntoOptions = BuildTurnIntoOptions();
        var block = BlockById(_blockMenuBlockId);
        var current = _turnIntoOptions.FindIndex(o => block is not null
            && string.Equals(o.Name, block.Type, StringComparison.Ordinal)
            && o.HeadingLevel == block.HeadingLevel);
        _turnIntoSelected = current >= 0 ? current : 0;
        _turnIntoScroll = 0;
        EnsureTurnIntoVisible();
        _turnIntoOpen = true;
    }

    private void EnsureTurnIntoVisible()
    {
        if (_turnIntoSelected < _turnIntoScroll) _turnIntoScroll = _turnIntoSelected;
        else if (_turnIntoSelected >= _turnIntoScroll + TurnIntoVisibleRows)
            _turnIntoScroll = _turnIntoSelected - TurnIntoVisibleRows + 1;
    }

    private void MoveTurnIntoSelection(int delta)
    {
        if (_turnIntoOptions.Count == 0) return;
        _turnIntoSelected = ((_turnIntoSelected + delta) % _turnIntoOptions.Count + _turnIntoOptions.Count) % _turnIntoOptions.Count;
        EnsureTurnIntoVisible();
    }

    private void SelectTurnInto(int index)
    {
        if (_turnIntoOptions.Count == 0) return;
        _turnIntoSelected = Math.Clamp(index, 0, _turnIntoOptions.Count - 1);
        EnsureTurnIntoVisible();
    }

    private void ApplyTurnIntoOption(BlockOption option)
    {
        var blockId = _blockMenuBlockId;
        CloseBlockMenu();
        if (_document is null) return;
        _document.SetBlockType(blockId, option.Name, option.HeadingLevel);
        _focusedBlockId = blockId;
        var block = BlockById(blockId);
        if (block is not null)
            _caretIndex = _selectionAnchor = Math.Clamp(_caretIndex, 0, block.Text.Length);
    }

    /// <summary>Mouse hover drives submenus like Notion: hovering a submenu row
    /// opens its panel, hovering another row closes it (cancelling color preview),
    /// hovering the panel itself keeps it open.</summary>
    private void UpdateSubmenuHover()
    {
        if (!_blockMenuOpen) return;
        if (_turnIntoOpen && _turnIntoRect.Contains(_hoverX, _hoverY)) return;
        if (_colorOpen && _colorRect.Contains(_hoverX, _hoverY)) return;
        if (!_blockMenuRect.Contains(_hoverX, _hoverY)) return;
        if (_blockMenuHoveredIndex < 0 || _blockMenuHoveredIndex >= _blockMenuItems.Count) return;
        var item = _blockMenuItems[_blockMenuHoveredIndex];
        _blockMenuSelected = _blockMenuHoveredIndex;
        switch (item.ActionId)
        {
            case "turninto":
                if (!_turnIntoOpen)
                {
                    _colorOpen = false;
                    CancelColorPreview();
                    OpenTurnIntoSubmenu();
                }
                break;
            case "textcolor":
                if (!(_colorOpen && _colorKind == "text"))
                {
                    _turnIntoOpen = false;
                    OpenColorSubmenu("text");
                }
                break;
            case "highlight":
                if (!(_colorOpen && _colorKind == "highlight"))
                {
                    _turnIntoOpen = false;
                    OpenColorSubmenu("highlight");
                }
                break;
            default:
                _turnIntoOpen = false;
                if (_colorOpen) CancelColorPreview();
                break;
        }
    }

    private void RenderTurnIntoSubmenu(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        const float rowH = 26f;
        const float menuW = 248f;
        var count = Math.Min(TurnIntoVisibleRows, _turnIntoOptions.Count);
        var h = count * rowH + 12f;
        var x = _blockMenuRect.X + _blockMenuRect.Width + 6f;
        if (x + menuW > bounds.X + bounds.Width - 4f)
            x = _blockMenuRect.X - menuW - 6f;
        x = Math.Clamp(x, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - menuW - 4f));
        var y = Math.Clamp(_blockMenuRect.Y, bounds.Y + 4f, Math.Max(bounds.Y + 4f, bounds.Y + bounds.Height - h - 4f));
        _turnIntoRect = new GpuRect(x, y, menuW, h);

        GpuDraw.FillNeumorphicRaised(gpu, _turnIntoRect, 6f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.9f);
        GpuDraw.DrawRoundedRect(gpu, _turnIntoRect, 6f, theme.Border, 1f);

        var currentBlock = BlockById(_blockMenuBlockId);
        var start = Math.Clamp(_turnIntoScroll, 0, Math.Max(0, _turnIntoOptions.Count - count));
        for (var i = 0; i < count; ++i)
        {
            var index = start + i;
            var option = _turnIntoOptions[index];
            var rowRect = new GpuRect(x + 6f, y + 6f + i * rowH, menuW - 12f, rowH);
            var hovered = rowRect.Contains(_hoverX, _hoverY);
            if (hovered) _turnIntoSelected = index;
            var selected = index == _turnIntoSelected;
            if (selected)
            {
                GpuDraw.FillInteractiveSurface(gpu, rowRect, 4f, theme, true, hovered ? 1f : 0f);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(rowRect.X, rowRect.Y + 4f, 3f, rowRect.Height - 8f), 1.5f, theme.Accent);
            }
            else if (hovered)
            {
                GpuDraw.FillInteractiveSurface(gpu, rowRect, 4f, theme, false, 1f);
            }
            GpuDraw.DrawText(gpu, cache, option.Marker,
                new GpuRect(rowRect.X + 6f, rowRect.Y + 5f, 26f, 16f), theme.TextMuted, 12f);
            GpuDraw.DrawText(gpu, cache, option.Label,
                new GpuRect(rowRect.X + 34f, rowRect.Y + 5f, rowRect.Width - 58f, 16f),
                theme.TextPrimary, 12f, bold: selected);
            var isCurrent = currentBlock is not null
                            && string.Equals(option.Name, currentBlock.Type, StringComparison.Ordinal)
                            && option.HeadingLevel == currentBlock.HeadingLevel;
            if (isCurrent)
                GpuDraw.DrawText(gpu, cache, "✓",
                    new GpuRect(rowRect.X + rowRect.Width - 24f, rowRect.Y + 5f, 16f, 16f), theme.Accent, 13f, bold: true);
            if (interactive)
            {
                var captured = option;
                var capturedIndex = index;
                _overlayTargets.Add((rowRect, () =>
                {
                    _turnIntoSelected = capturedIndex;
                    ApplyTurnIntoOption(captured);
                }));
            }
        }
    }

    // ---- Block-level color submenus (text color / highlight, live preview) ----

    private static readonly (string Value, string Label)[] ColorRows = new[]
    {
        ("", "Default"),
        ("gray", "Gray"), ("red", "Red"), ("orange", "Orange"), ("yellow", "Yellow"),
        ("green", "Green"), ("blue", "Blue"), ("purple", "Purple"), ("pink", "Pink"), ("brown", "Brown")
    };

    private string EffectiveTextColor(BlockViewModel block)
        => _colorPreviewActive && _colorPreviewBlockId == block.Id ? _colorPreviewTextColor : block.TextColor;

    private string EffectiveHighlightColor(BlockViewModel block)
        => _colorPreviewActive && _colorPreviewBlockId == block.Id ? _colorPreviewHighlightColor : block.HighlightColor;

    private void OpenColorSubmenu(string kind)
    {
        _colorKind = kind;
        _turnIntoOpen = false;
        var block = BlockById(_blockMenuBlockId);
        _colorPreviewActive = true;
        _colorPreviewBlockId = _blockMenuBlockId;
        _colorPreviewTextColor = block?.TextColor ?? string.Empty;
        _colorPreviewHighlightColor = block?.HighlightColor ?? string.Empty;
        var value = kind == "text" ? _colorPreviewTextColor : _colorPreviewHighlightColor;
        _colorSelected = Math.Max(0, Array.FindIndex(ColorRows, r => r.Value == value));
        _colorOpen = true;
    }

    private void CancelColorPreview()
    {
        _colorPreviewActive = false;
        _colorOpen = false;
    }

    private void PreviewColorRow(int index)
    {
        if (index < 0 || index >= ColorRows.Length) return;
        var value = ColorRows[index].Value;
        if (_colorKind == "text") _colorPreviewTextColor = value;
        else _colorPreviewHighlightColor = value;
    }

    private void MoveColorSelection(int delta)
    {
        _colorSelected = ((_colorSelected + delta) % ColorRows.Length + ColorRows.Length) % ColorRows.Length;
        PreviewColorRow(_colorSelected);
    }

    private void CommitColorSelection()
    {
        var blockId = _blockMenuBlockId;
        var kind = _colorKind;
        var value = kind == "text" ? _colorPreviewTextColor : _colorPreviewHighlightColor;
        CloseBlockMenu();
        if (_document is null) return;
        _document.SetBlockMetadata(blockId,
            kind == "text" ? Block.TextColorMetadataKey : Block.HighlightColorMetadataKey,
            value.Length == 0 ? null : value);
    }

    private void RenderColorSubmenu(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        const float rowH = 26f;
        const float menuW = 248f;
        const float headerH = 20f;
        var h = headerH + ColorRows.Length * rowH + 12f;
        var x = _blockMenuRect.X + _blockMenuRect.Width + 6f;
        if (x + menuW > bounds.X + bounds.Width - 4f)
            x = _blockMenuRect.X - menuW - 6f;
        x = Math.Clamp(x, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - menuW - 4f));
        var y = Math.Clamp(_blockMenuRect.Y, bounds.Y + 4f, Math.Max(bounds.Y + 4f, bounds.Y + bounds.Height - h - 4f));
        _colorRect = new GpuRect(x, y, menuW, h);

        GpuDraw.FillNeumorphicRaised(gpu, _colorRect, 6f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.9f);
        GpuDraw.DrawRoundedRect(gpu, _colorRect, 6f, theme.Border, 1f);
        GpuDraw.DrawText(gpu, cache, _colorKind == "text" ? "TEXT COLOR" : "HIGHLIGHT",
            new GpuRect(x + 12f, y + 8f, menuW - 24f, 14f), theme.TextMuted, 10f, bold: true);

        var previewValue = _colorKind == "text" ? _colorPreviewTextColor : _colorPreviewHighlightColor;
        for (var i = 0; i < ColorRows.Length; ++i)
        {
            var (value, label) = ColorRows[i];
            var rowRect = new GpuRect(x + 6f, y + 6f + headerH + i * rowH, menuW - 12f, rowH);
            var hovered = rowRect.Contains(_hoverX, _hoverY);
            if (hovered)
            {
                _colorSelected = i;
                PreviewColorRow(i);
                previewValue = value;
            }
            var selected = i == _colorSelected;
            if (selected)
            {
                GpuDraw.FillInteractiveSurface(gpu, rowRect, 4f, theme, true, hovered ? 1f : 0f);
                GpuDraw.FillRoundedRect(gpu, new GpuRect(rowRect.X, rowRect.Y + 4f, 3f, rowRect.Height - 8f), 1.5f, theme.Accent);
            }
            else if (hovered)
            {
                GpuDraw.FillInteractiveSurface(gpu, rowRect, 4f, theme, false, 1f);
            }

            var swatch = new GpuRect(rowRect.X + 8f, rowRect.Y + 5f, 16f, 16f);
            if (value.Length == 0)
            {
                GpuDraw.DrawRoundedRect(gpu, swatch, 8f, theme.TextMuted, 1.2f);
                GpuDraw.DrawLine(gpu, swatch.X + 3f, swatch.Y + swatch.Height - 3f,
                    swatch.X + swatch.Width - 3f, swatch.Y + 3f, theme.TextMuted, 1.2f);
            }
            else if (_colorKind == "text")
            {
                GpuDraw.FillRoundedRect(gpu, swatch, 8f, Phase0ColorBrush(value));
            }
            else
            {
                GpuDraw.FillRoundedRect(gpu, swatch, 8f, WithAlpha(Phase0ColorBrush(value), 0.75f));
            }

            GpuDraw.DrawText(gpu, cache, label,
                new GpuRect(rowRect.X + 32f, rowRect.Y + 5f, rowRect.Width - 56f, 16f),
                theme.TextPrimary, 12f, bold: selected);
            if (value == previewValue)
                GpuDraw.DrawText(gpu, cache, "✓",
                    new GpuRect(rowRect.X + rowRect.Width - 24f, rowRect.Y + 5f, 16f, 16f), theme.Accent, 13f, bold: true);

            if (interactive)
            {
                var capturedIndex = i;
                _overlayTargets.Add((rowRect, () =>
                {
                    _colorSelected = capturedIndex;
                    PreviewColorRow(capturedIndex);
                    CommitColorSelection();
                }));
            }
        }
    }

    private void RenderBlockMenu(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        const float itemH = 26f;
        const float headerH = 22f;
        const float menuW = 248f;
        var visible = _blockMenuItems.Skip(_blockMenuScroll).Take(BlockMenuVisibleRows).ToList();
        var h = 12f;
        foreach (var item in visible) h += item.IsHeader ? headerH : itemH;

        var x = Math.Clamp(_blockMenuAnchor.X + 20f, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - menuW - 4f));
        var y = _blockMenuAnchor.Y + 24f;
        if (y + h > bounds.Y + bounds.Height - 4f) y = Math.Max(bounds.Y + 4f, _blockMenuAnchor.Y - h - 6f);
        _blockMenuRect = new GpuRect(x, y, menuW, h);
        _blockMenuHoveredIndex = -1;

        GpuDraw.FillNeumorphicRaised(gpu, _blockMenuRect, 6f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.9f);
        GpuDraw.DrawRoundedRect(gpu, _blockMenuRect, 6f, theme.Border, 1f);

        var rowY = y + 6f;
        for (var i = 0; i < visible.Count; ++i)
        {
            var item = visible[i];
            var index = _blockMenuScroll + i;
            var rowH = item.IsHeader ? headerH : itemH;
            var rowRect = new GpuRect(x + 6f, rowY, menuW - 12f, rowH);
            if (item.IsHeader)
            {
                GpuDraw.DrawText(gpu, cache, item.Label.ToUpperInvariant(),
                    new GpuRect(rowRect.X + 6f, rowRect.Y + 4f, rowRect.Width - 12f, 14f),
                    theme.TextMuted, 9.5f, bold: true);
            }
            else
            {
                var selected = index == _blockMenuSelected;
                if (selected)
                {
                    GpuDraw.FillInteractiveSurface(gpu, rowRect, 4f, theme, true,
                        rowRect.Contains(_hoverX, _hoverY) ? 1f : 0f);
                    GpuDraw.FillRoundedRect(gpu, new GpuRect(rowRect.X, rowRect.Y + 4f, 3f, rowRect.Height - 8f), 1.5f, theme.Accent);
                }
                GpuDraw.DrawText(gpu, cache, item.Label,
                    new GpuRect(rowRect.X + 10f, rowRect.Y + 5f, rowRect.Width - 20f, 16f),
                    item.ActionId == "delete" ? GpuColor.FromHex(0xEF4444) : theme.TextPrimary, 12f,
                    bold: selected);
                if (rowRect.Contains(_hoverX, _hoverY)) _blockMenuHoveredIndex = index;
                if (item.ActionId is "turninto" or "textcolor" or "highlight")
                    GpuDraw.DrawText(gpu, cache, "›",
                        new GpuRect(rowRect.X + rowRect.Width - 24f, rowRect.Y + 4f, 16f, 16f), theme.TextMuted, 14f);
                if (item.Option is { Shortcut.Length: > 0 } option)
                {
                    GpuDraw.DrawText(gpu, cache, option.Shortcut,
                        new GpuRect(rowRect.X + rowRect.Width - 86f, rowRect.Y + 5f, 76f, 16f),
                        theme.TextMuted, 11f);
                }
                if (interactive)
                {
                    var captured = item;
                    _overlayTargets.Add((rowRect, () =>
                    {
                        _blockMenuSelected = _blockMenuItems.IndexOf(captured);
                        ApplyBlockMenuItem(captured);
                    }));
                }
            }
            rowY += rowH;
        }
    }

    // ---- Find & replace ----

    private bool _findOpen;
    private bool _findReplaceMode;
    private bool _findFieldActive;
    private int _findActiveField;
    private string _findQuery = string.Empty;
    private string _findReplacement = string.Empty;
    private int _findQueryCaret;
    private int _findQueryAnchor;
    private int _findReplacementCaret;
    private int _findReplacementAnchor;
    private bool _findCaseSensitive;
    private List<FindMatch> _findMatches = new();
    private int _findIndex = -1;
    private GpuRect _findBarRect;

    private void OpenFindBar(bool replaceMode)
    {
        if (_document is null) return;
        if (!_findOpen)
        {
            _findOpen = true;
            _findReplaceMode = replaceMode;
            _findFieldActive = true;
            _findActiveField = replaceMode ? 1 : 0;
            RecomputeFindMatches(jump: true);
        }
        else
        {
            _findReplaceMode = replaceMode;
            _findFieldActive = true;
            if (replaceMode) _findActiveField = 1;
        }
        Program.Motion.RequestFrame();
    }

    private void CloseFindBar()
    {
        _findOpen = false;
        _findFieldActive = false;
    }

    private void RecomputeFindMatches(bool jump)
    {
        if (_document is null || _findQuery.Length == 0)
        {
            _findMatches = new List<FindMatch>();
            _findIndex = -1;
            return;
        }
        _findMatches = _document.FindMatches(_findQuery, _findCaseSensitive);
        if (_findMatches.Count == 0)
        {
            _findIndex = -1;
            return;
        }
        var blocks = _document.Blocks.ToList();
        var focusIndex = blocks.FindIndex(b => b.Id == _focusedBlockId);
        var chosen = 0;
        for (var i = 0; i < _findMatches.Count; ++i)
        {
            var matchIndex = blocks.FindIndex(b => b.Id == _findMatches[i].BlockId);
            if (matchIndex > focusIndex || (matchIndex == focusIndex && _findMatches[i].Start >= _caretIndex))
            {
                chosen = i;
                break;
            }
            if (i == _findMatches.Count - 1) chosen = 0;
        }
        _findIndex = chosen;
        if (jump) GoToFindMatch(chosen);
    }

    private void GoToFindMatch(int index)
    {
        if (index < 0 || index >= _findMatches.Count) return;
        _findIndex = index;
        var match = _findMatches[index];
        _focusedBlockId = match.BlockId;
        _selectionAnchorBlockId = match.BlockId;
        _anchorStampBlockId = match.BlockId;
        _selectionAnchor = match.Start;
        _anchorStampIndex = match.Start;
        _caretIndex = match.End;
        _scrollToFocusedBlock = true;
    }

    private void FindNext()
    {
        if (_findMatches.Count == 0) RecomputeFindMatches(jump: false);
        if (_findMatches.Count == 0) return;
        GoToFindMatch((_findIndex + 1) % _findMatches.Count);
    }

    private void FindPrev()
    {
        if (_findMatches.Count == 0) RecomputeFindMatches(jump: false);
        if (_findMatches.Count == 0) return;
        GoToFindMatch((_findIndex - 1 + _findMatches.Count) % _findMatches.Count);
    }

    private void FindReplaceCurrent()
    {
        if (_document is null || _findIndex < 0 || _findIndex >= _findMatches.Count) return;
        _document.ReplaceMatch(_findMatches[_findIndex], _findReplacement);
        RecomputeFindMatches(jump: false);
        if (_findMatches.Count > 0)
            GoToFindMatch(Math.Min(_findIndex < 0 ? 0 : _findIndex, _findMatches.Count - 1));
    }

    private void FindReplaceAll()
    {
        if (_document is null || _findQuery.Length == 0) return;
        _document.ReplaceAllMatches(_findQuery, _findReplacement, _findCaseSensitive);
        RecomputeFindMatches(jump: false);
        if (_findMatches.Count > 0) GoToFindMatch(0);
    }

    private (string Text, int Caret, int Anchor) GetFindField(bool replaceField)
        => replaceField
            ? (_findReplacement, _findReplacementCaret, _findReplacementAnchor)
            : (_findQuery, _findQueryCaret, _findQueryAnchor);

    private void SetFindField(bool replaceField, string text, int caret, int anchor)
    {
        if (replaceField)
        {
            _findReplacement = text;
            _findReplacementCaret = caret;
            _findReplacementAnchor = anchor;
        }
        else
        {
            _findQuery = text;
            _findQueryCaret = caret;
            _findQueryAnchor = anchor;
        }
    }

    private void FindFieldInsertChar(bool replaceField, char ch)
    {
        var (text, caret, anchor) = GetFindField(replaceField);
        var s = Math.Min(Math.Clamp(caret, 0, text.Length), Math.Clamp(anchor, 0, text.Length));
        var e = Math.Max(Math.Clamp(caret, 0, text.Length), Math.Clamp(anchor, 0, text.Length));
        SetFindField(replaceField, text[..s] + ch + text[e..], s + 1, s + 1);
        if (!replaceField) RecomputeFindMatches(jump: true);
    }

    private void FindFieldBackspace(bool replaceField)
    {
        var (text, caret, anchor) = GetFindField(replaceField);
        var s = Math.Min(caret, anchor);
        var e = Math.Max(caret, anchor);
        if (e == s && s > 0) s -= 1;
        if (e == s) return;
        SetFindField(replaceField, text.Remove(s, e - s), s, s);
        if (!replaceField) RecomputeFindMatches(jump: true);
    }

    private void FindFieldDelete(bool replaceField)
    {
        var (text, caret, anchor) = GetFindField(replaceField);
        var s = Math.Min(caret, anchor);
        var e = Math.Max(caret, anchor);
        if (e == s && s < text.Length) e = s + 1;
        if (e == s) return;
        SetFindField(replaceField, text.Remove(s, e - s), s, s);
        if (!replaceField) RecomputeFindMatches(jump: true);
    }

    private void MoveFindCaret(bool replaceField, int delta, bool extend)
    {
        var (text, caret, anchor) = GetFindField(replaceField);
        var next = Math.Clamp(caret + delta, 0, text.Length);
        SetFindField(replaceField, text, next, extend ? anchor : next);
    }

    private void SetFindCaret(bool replaceField, int caret, bool extend)
    {
        var (text, _, anchor) = GetFindField(replaceField);
        var next = Math.Clamp(caret, 0, text.Length);
        SetFindField(replaceField, text, next, extend ? anchor : next);
    }

    private void RenderFindBar(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        var w = _findReplaceMode ? 356f : 332f;
        var h = _findReplaceMode ? 78f : 46f;
        var x = bounds.X + bounds.Width - w - 16f;
        var y = bounds.Y + 14f;
        _findBarRect = new GpuRect(x, y, w, h);

        GpuDraw.FillNeumorphicRaised(gpu, _findBarRect, 8f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.92f);
        GpuDraw.DrawRoundedRect(gpu, _findBarRect, 8f, theme.Border, 1f);

        float clusterX = x + w - 196f;
        var inputW = clusterX - x - 18f;

        DrawFindInput(gpu, cache, theme, new GpuRect(x + 10f, y + 10f, inputW, 24f),
            _findQuery, _findQueryCaret, _findQueryAnchor, "Find", _findFieldActive && _findActiveField == 0, interactive, 0);
        if (_findReplaceMode)
        {
            DrawFindInput(gpu, cache, theme, new GpuRect(x + 10f, y + 42f, inputW, 24f),
                _findReplacement, _findReplacementCaret, _findReplacementAnchor, "Replace", _findFieldActive && _findActiveField == 1, interactive, 1);
        }

        var countText = _findQuery.Length == 0 ? string.Empty
            : _findMatches.Count == 0 ? "No results"
            : $"{_findIndex + 1}/{_findMatches.Count}";
        GpuDraw.DrawText(gpu, cache, countText, new GpuRect(clusterX, y + 14f, 56f, 16f),
            theme.TextMuted, 11f, bold: true);

        DrawFindButton(gpu, cache, theme, new GpuRect(clusterX + 58f, y + 10f, 38f, 24f), "Prev", interactive,
            () => FindPrev());
        DrawFindButton(gpu, cache, theme, new GpuRect(clusterX + 100f, y + 10f, 38f, 24f), "Next", interactive,
            () => FindNext());
        DrawFindButton(gpu, cache, theme, new GpuRect(clusterX + 142f, y + 10f, 26f, 24f), "Aa", interactive,
            () => { _findCaseSensitive = !_findCaseSensitive; RecomputeFindMatches(jump: true); },
            _findCaseSensitive);
        DrawFindButton(gpu, cache, theme, new GpuRect(clusterX + 172f, y + 10f, 22f, 24f), "×", interactive,
            () => CloseFindBar());

        if (_findReplaceMode)
        {
            DrawFindButton(gpu, cache, theme, new GpuRect(clusterX + 58f, y + 42f, 62f, 24f), "Replace", interactive,
                () => FindReplaceCurrent());
            DrawFindButton(gpu, cache, theme, new GpuRect(clusterX + 124f, y + 42f, 38f, 24f), "All", interactive,
                () => FindReplaceAll());
            GpuDraw.DrawText(gpu, cache, "Esc to close", new GpuRect(clusterX + 166f, y + 46f, 90f, 16f),
                theme.TextMuted, 10f);
        }
    }

    private void DrawFindInput(GpuDevice gpu, TextLayoutCache cache, ThemePalette theme, GpuRect rect,
        string text, int caret, int anchor, string placeholder, bool isActive, bool interactive, int field)
    {
        GpuDraw.FillRoundedRect(gpu, rect, 5f, theme.SurfaceBackground with { A = 1f });
        GpuDraw.DrawRoundedRect(gpu, rect, 5f, isActive ? theme.Accent : theme.Border, isActive ? 1.5f : 1f);

        var display = text;
        var displayCaret = Math.Clamp(caret, 0, text.Length);
        var displayAnchor = Math.Clamp(anchor, 0, text.Length);
        if (text.Length > 26)
        {
            var start = Math.Clamp(displayCaret - 20, 0, Math.Max(0, text.Length - 26));
            display = text[start..Math.Min(text.Length, start + 26)];
            displayCaret -= start;
            displayAnchor -= start;
        }

        if (anchor != caret)
        {
            var s = Math.Min(Math.Clamp(displayAnchor, 0, display.Length), Math.Clamp(displayCaret, 0, display.Length));
            var e = Math.Max(Math.Clamp(displayAnchor, 0, display.Length), Math.Clamp(displayCaret, 0, display.Length));
            if (e > s)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(rect.X + 8f + s * 6.4f, rect.Y + 4f, (e - s) * 6.4f, rect.Height - 8f),
                    2f, theme.SelectionTint);
        }

        GpuDraw.DrawText(gpu, cache, text.Length == 0 ? placeholder : display,
            new GpuRect(rect.X + 8f, rect.Y + 4f, rect.Width - 16f, rect.Height - 8f),
            text.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12.5f);
        if (isActive)
        {
            var caretX = rect.X + 8f + Math.Clamp(displayCaret, 0, display.Length) * 6.4f;
            GpuDraw.DrawLine(gpu, caretX, rect.Y + 5f, caretX, rect.Y + rect.Height - 5f, theme.Accent, 1.5f);
        }

        if (interactive)
        {
            _overlayTargets.Add((rect, () =>
            {
                _findFieldActive = true;
                _findActiveField = field;
            }));
        }
    }

    private void DrawFindButton(GpuDevice gpu, TextLayoutCache cache, ThemePalette theme, GpuRect rect,
        string label, bool interactive, Action onClick, bool active = false)
    {
        var hover = rect.Contains(_hoverX, _hoverY) ? 1f : 0f;
        GpuDraw.FillInteractiveSurface(gpu, rect, 5f, theme, active, hover);
        GpuDraw.DrawText(gpu, cache, label, new GpuRect(rect.X + 2f, rect.Y + 5f, rect.Width - 4f, 14f),
            active ? theme.Accent : theme.TextPrimary, 11f, bold: active);
        if (interactive) _overlayTargets.Add((rect, onClick));
    }

    // ---- Comments ----

    private bool _commentComposerOpen;
    private string _commentBlockId = string.Empty;
    private int _commentRangeStart = -1;
    private int _commentRangeEnd = -1;
    private string? _commentThreadId;
    private string _commentText = string.Empty;
    private int _commentCaret;
    private GpuRect _commentComposerRect;

    private bool _commentsPanelOpen;
    private string _commentsPanelBlockId = string.Empty;
    private GpuRect _commentsPanelRect;
    private IReadOnlyList<CommentThread> _commentsPanelThreads = Array.Empty<CommentThread>();

    private readonly Dictionary<string, int> _commentCounts = new(StringComparer.Ordinal);

    private void RefreshCommentCounts()
    {
        _commentCounts.Clear();
        if (_document?.DocumentPath is null) return;
        foreach (var thread in CommentStore.ForDocument(null, _document.DocumentPath))
        {
            if (thread.Resolved) continue;
            _commentCounts[thread.BlockId] = _commentCounts.TryGetValue(thread.BlockId, out var c) ? c + 1 : 1;
        }
    }

    private void OpenCommentComposer(string blockId, int rangeStart, int rangeEnd, string? threadId)
    {
        _commentBlockId = blockId;
        _commentRangeStart = rangeStart;
        _commentRangeEnd = rangeEnd;
        _commentThreadId = threadId;
        _commentText = string.Empty;
        _commentCaret = 0;
        _commentComposerOpen = true;
    }

    private void SubmitComment()
    {
        _commentComposerOpen = false;
        if (_document?.DocumentPath is null) return;
        var text = _commentText.Trim();
        if (text.Length == 0) return;
        if (_commentThreadId is not null)
            CommentStore.Reply(null, _commentThreadId, "You", text);
        else
            CommentStore.AddThread(null, _document.DocumentPath, _commentBlockId,
                _commentRangeStart, _commentRangeEnd, "You", text);
        RefreshCommentCounts();
        OpenCommentsPanel(_commentBlockId);
    }

    private void OpenCommentsPanel(string blockId)
    {
        _commentsPanelBlockId = blockId;
        _commentsPanelOpen = true;
        _commentsPanelThreads = _document?.DocumentPath is null
            ? Array.Empty<CommentThread>()
            : CommentStore.ForBlock(null, _document.DocumentPath, blockId);
    }

    private void DrawCommentPill(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, float paperX, float y, ThemePalette theme)
    {
        if (!_commentCounts.TryGetValue(block.Id, out var count) || count == 0) return;
        var rect = new GpuRect(paperX + 30f, y + 2f, 20f, 14f);
        GpuDraw.FillRoundedRect(gpu, rect, 7f, theme.Accent with { A = 0.92f });
        GpuDraw.DrawText(gpu, cache, count.ToString(),
            new GpuRect(rect.X, rect.Y + 1f, 20f, 12f),
            theme.SurfaceBackground with { A = 1f }, 9.5f, bold: true);
        var capturedId = block.Id;
        _overlayTargets.Add((rect, () => OpenCommentsPanel(capturedId)));
    }

    private void RenderCommentComposer(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        const float w = 330f;
        const float h = 74f;
        var hit = _blockHitBoxes.FirstOrDefault(hb => hb.Block.Id == _commentBlockId);
        float x, y;
        if (hit is not null)
        {
            x = Math.Clamp(hit.TextRect.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - w - 8f));
            y = hit.TextRect.Y + hit.TextRect.Height + 8f;
            if (y + h > bounds.Y + bounds.Height - 8f)
                y = Math.Max(bounds.Y + 8f, hit.TextRect.Y - h - 8f);
        }
        else
        {
            x = bounds.X + bounds.Width - w - 16f;
            y = bounds.Y + 60f;
        }
        _commentComposerRect = new GpuRect(x, y, w, h);
        GpuDraw.FillNeumorphicRaised(gpu, _commentComposerRect, 8f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.95f);
        GpuDraw.DrawRoundedRect(gpu, _commentComposerRect, 8f, theme.Accent, 1.2f);

        GpuDraw.DrawText(gpu, cache, _commentThreadId is not null ? "Reply" : "New comment",
            new GpuRect(x + 12f, y + 8f, w - 24f, 16f), theme.TextPrimary, 12f, bold: true);

        var inputRect = new GpuRect(x + 12f, y + 28f, w - 24f, 22f);
        GpuDraw.FillRoundedRect(gpu, inputRect, 5f, theme.SurfaceBackground with { A = 1f });
        var shown = _commentText;
        var shownCaret = Math.Clamp(_commentCaret, 0, shown.Length);
        if (shown.Length > 42)
        {
            var start = Math.Clamp(shownCaret - 34, 0, shown.Length - 42);
            shown = shown[start..(start + 42)];
            shownCaret -= start;
        }
        GpuDraw.DrawText(gpu, cache, shown.Length == 0 ? "Write a comment…" : shown,
            new GpuRect(inputRect.X + 8f, inputRect.Y + 4f, inputRect.Width - 16f, 14f),
            shown.Length == 0 ? theme.TextMuted : theme.TextPrimary, 12.5f);
        var caretX = inputRect.X + 8f + shownCaret * 6.4f;
        GpuDraw.DrawLine(gpu, caretX, inputRect.Y + 4f, caretX, inputRect.Y + inputRect.Height - 4f, theme.Accent, 1.5f);

        GpuDraw.DrawText(gpu, cache, "Enter to post · Esc to cancel",
            new GpuRect(x + 12f, y + 54f, w - 24f, 14f), theme.TextMuted, 10.5f);
    }

    private void RenderCommentsPanel(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        const float w = 320f;
        var x = bounds.X + bounds.Width - w - 16f;
        var y = bounds.Y + 56f;
        var maxH = Math.Max(140f, bounds.Height - 76f);
        var h = Math.Min(maxH, 84f + _commentsPanelThreads.Sum(t => 34f + t.Messages.Sum(m => WrapCommentLines(m.Text, 44).Count * 15f + 14f)));
        _commentsPanelRect = new GpuRect(x, y, w, h);
        var bottom = y + h;

        GpuDraw.FillNeumorphicRaised(gpu, _commentsPanelRect, 8f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.95f);
        GpuDraw.DrawRoundedRect(gpu, _commentsPanelRect, 8f, theme.Border, 1f);

        var blockText = BlockById(_commentsPanelBlockId)?.Text ?? string.Empty;
        var cleanBlock = blockText.Replace("\r", " ", StringComparison.Ordinal).Replace("\n", " ", StringComparison.Ordinal);
        if (cleanBlock.Length > 70) cleanBlock = cleanBlock[..70] + "…";
        GpuDraw.DrawText(gpu, cache, "Comments", new GpuRect(x + 14f, y + 10f, 120f, 18f), theme.TextPrimary, 13f, bold: true);
        GpuDraw.DrawText(gpu, cache, cleanBlock, new GpuRect(x + 110f, y + 12f, w - 160f, 14f), theme.TextMuted, 11f);
        DrawFindButton(gpu, cache, theme, new GpuRect(x + w - 36f, y + 8f, 24f, 22f), "×", interactive,
            () => _commentsPanelOpen = false);

        var cy = y + 38f;
        var shownThreads = 0;
        foreach (var thread in _commentsPanelThreads)
        {
            var threadId = thread.Id;
            var headerColor = thread.Resolved ? theme.TextMuted : theme.TextSecondary;
            var when = thread.CreatedUtc.ToLocalTime().ToString("MMM d, HH:mm");
            GpuDraw.DrawText(gpu, cache,
                thread.Resolved ? $"Resolved · {when}" : when,
                new GpuRect(x + 14f, cy, w - 28f, 14f), headerColor, 10.5f, bold: !thread.Resolved);
            cy += 16f;

            foreach (var message in thread.Messages)
            {
                var alphaBoost = thread.Resolved ? 0.55f : 1f;
                var color = new GpuColor(theme.TextPrimary.R, theme.TextPrimary.G, theme.TextPrimary.B, theme.TextPrimary.A * alphaBoost);
                foreach (var line in WrapCommentLines(message.Text, 44))
                {
                    if (cy > bottom - 34f) break;
                    GpuDraw.DrawText(gpu, cache, line, new GpuRect(x + 14f, cy, w - 28f, 14f), color, 12f);
                    cy += 15f;
                }
                cy += 2f;
                if (cy > bottom - 34f) break;
            }

            if (cy <= bottom - 30f)
            {
                DrawFindButton(gpu, cache, theme, new GpuRect(x + 14f, cy, 52f, 20f), "Reply", interactive,
                    () => OpenCommentComposer(_commentsPanelBlockId, thread.RangeStart, thread.RangeEnd, threadId));
                DrawFindButton(gpu, cache, theme, new GpuRect(x + 70f, cy, 84f, 20f),
                    thread.Resolved ? "Reopen" : "Resolve", interactive,
                    () =>
                    {
                        if (_document?.DocumentPath is not null)
                            CommentStore.SetResolved(null, threadId, !thread.Resolved);
                        RefreshCommentCounts();
                        OpenCommentsPanel(_commentsPanelBlockId);
                    });
            }
            cy += 28f;
            ++shownThreads;
            if (cy > bottom - 30f) break;
        }

        if (shownThreads < _commentsPanelThreads.Count && cy <= bottom - 18f)
        {
            GpuDraw.DrawText(gpu, cache, $"+{_commentsPanelThreads.Count - shownThreads} more",
                new GpuRect(x + 14f, cy, w - 28f, 14f), theme.TextMuted, 11f);
        }
    }

    private static List<string> WrapCommentLines(string text, int maxChars)
    {
        var lines = new List<string>();
        foreach (var paragraph in text.Split('\n'))
        {
            if (paragraph.Length == 0) { lines.Add(string.Empty); continue; }
            var current = string.Empty;
            foreach (var word in paragraph.Split(' ', StringSplitOptions.RemoveEmptyEntries))
            {
                if (current.Length == 0) current = word;
                else if (current.Length + 1 + word.Length <= maxChars) current += " " + word;
                else { lines.Add(current); current = word; }
                while (current.Length > maxChars)
                {
                    lines.Add(current[..maxChars]);
                    current = current[maxChars..];
                }
            }
            lines.Add(current);
        }
        return lines;
    }

    // ---- @mention menu (page links, dates, people) ----

    private bool _mentionOpen;
    private int _mentionStartPos;
    private int _mentionSelected;
    private int _mentionScroll;

    private sealed record MentionItem(string Kind, string Label, string InsertText);

    private List<MentionItem> _mentionMatches = new();

    private void UpdateMentionPopup(string text)
    {
        var caret = _caretIndex;
        if (caret < 0) { _mentionOpen = false; return; }
        var at = -1;
        for (var i = Math.Min(caret, text.Length) - 1; i >= 0; --i)
        {
            if (text[i] == '@') { at = i; break; }
            if (char.IsWhiteSpace(text[i]) || text[i] is '[' or ']' or '(' or ')' or '\n') break;
        }
        if (at < 0) { _mentionOpen = false; return; }
        if (at > 0 && !char.IsWhiteSpace(text[at - 1]) && text[at - 1] is not ('(' or '[' or '{' or '"' or '\''))
        {
            _mentionOpen = false;
            return;
        }
        var query = text[(at + 1)..Math.Min(caret, text.Length)];
        _mentionMatches = BuildMentionMatches(query);
        _mentionStartPos = at;
        _mentionSelected = 0;
        _mentionScroll = 0;
        _mentionOpen = _mentionMatches.Count > 0;
    }

    private List<MentionItem> BuildMentionMatches(string query)
    {
        var items = new List<MentionItem>();
        var today = DateTime.Today;
        var dates = new (string Key, string Label, DateTime Date)[]
        {
            ("today", "Today", today),
            ("tomorrow", "Tomorrow", today.AddDays(1)),
            ("yesterday", "Yesterday", today.AddDays(-1))
        };
        foreach (var (key, label, date) in dates)
        {
            var formatted = date.ToString("MMM d, yyyy", CultureInfo.InvariantCulture);
            if (query.Length == 0
                || key.Contains(query, StringComparison.OrdinalIgnoreCase)
                || formatted.Contains(query, StringComparison.OrdinalIgnoreCase))
                items.Add(new MentionItem("date", $"{label} · {formatted}", formatted));
        }
        foreach (var person in new[] { "You", "AI Assistant" })
        {
            if (query.Length == 0 || person.Contains(query, StringComparison.OrdinalIgnoreCase))
                items.Add(new MentionItem("person", person, "@" + person));
        }
        foreach (var title in Program.ViewModel.Documents
                     .Select(d => d.Title)
                     .Where(t => t.Length > 0 && (query.Length == 0 || t.Contains(query, StringComparison.OrdinalIgnoreCase)))
                     .Take(8))
        {
            items.Add(new MentionItem("page", title, "[[" + title + "]]"));
        }
        return items;
    }

    private void ApplyMention(MentionItem item)
    {
        _mentionOpen = false;
        if (_document is null) return;
        var block = BlockById(_focusedBlockId);
        if (block is null) return;
        var end = Math.Clamp(_caretIndex, 0, block.Text.Length);
        var start = Math.Clamp(_mentionStartPos, 0, end);
        var needsSpace = item.Kind != "page" && (end >= block.Text.Length || !char.IsWhiteSpace(block.Text[end]));
        var replacement = needsSpace ? item.InsertText + " " : item.InsertText;
        _document.SetBlockText(block, block.Text[..start] + replacement + block.Text[end..]);
        _caretIndex = _selectionAnchor = start + replacement.Length;
        _selectionAnchorBlockId = block.Id;
    }

    private bool HandleMentionWheel(int delta)
    {
        if (!_mentionOpen) return false;
        var maxScroll = Math.Max(0, _mentionMatches.Count - 8);
        _mentionScroll = Math.Clamp(_mentionScroll + (delta > 0 ? -1 : 1), 0, maxScroll);
        return true;
    }

    private void RenderMentionMenu(GpuDevice gpu, TextLayoutCache cache, float caretX, float caretY, GpuRect bounds, ThemePalette theme)
    {
        var block = BlockById(_focusedBlockId);
        if (block is null || _caretIndex <= _mentionStartPos
            || _mentionStartPos < 0 || _mentionStartPos >= block.Text.Length
            || block.Text[_mentionStartPos] != '@')
        {
            _mentionOpen = false;
            return;
        }

        const float menuW = 256f;
        const int maxVisible = 8;
        var count = Math.Min(maxVisible, _mentionMatches.Count);
        if (count == 0) return;
        var menuH = count * 26f + 10f;
        var belowY = caretY + 24f;
        var menuY = belowY + menuH <= bounds.Y + bounds.Height - 4f
            ? belowY
            : Math.Max(bounds.Y + 4f, caretY - menuH - 4f);
        var menuX = Math.Clamp(caretX, bounds.X + 4f, Math.Max(bounds.X + 4f, bounds.X + bounds.Width - menuW - 4f));
        var menuRect = new GpuRect(menuX, menuY, menuW, menuH);

        GpuDraw.FillNeumorphicRaised(gpu, menuRect, 6f, theme, theme.TabActiveBackground with { A = 1f }, meshOpacity: 0.9f);
        GpuDraw.DrawRoundedRect(gpu, menuRect, 6f, theme.Border, 1f);

        var start = Math.Clamp(_mentionScroll, 0, Math.Max(0, _mentionMatches.Count - count));
        for (var i = 0; i < count; ++i)
        {
            var index = start + i;
            var item = _mentionMatches[index];
            var rowRect = new GpuRect(menuRect.X + 6f, menuY + 5f + i * 26f, menuRect.Width - 12f, 24f);
            if (rowRect.Contains(_hoverX, _hoverY)) _mentionSelected = index;
            if (index == _mentionSelected)
                GpuDraw.FillRoundedRect(gpu, rowRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, item.Label,
                new GpuRect(rowRect.X + 8f, rowRect.Y + 5f, rowRect.Width - 68f, 16f), theme.TextPrimary, 12f);
            GpuDraw.DrawText(gpu, cache, item.Kind,
                new GpuRect(rowRect.X + rowRect.Width - 58f, rowRect.Y + 6f, 50f, 14f), theme.TextMuted, 9.5f);
            var captured = item;
            var capturedIndex = index;
            _overlayTargets.Add((rowRect, () =>
            {
                _mentionSelected = capturedIndex;
                ApplyMention(captured);
            }));
        }
    }

    // ---- Rich clipboard ----

    private void SetRichClipboard(string markdown, string htmlFragment, string templnoteJson)
    {
        Win32.SetClipboardFormats(Program.WindowHandle, new List<(uint, byte[])>
        {
            (13, Encoding.Unicode.GetBytes(markdown + '\0')),
            (Win32.HtmlClipboardFormat, Encoding.UTF8.GetBytes(BuildCfHtml(htmlFragment))),
            (Win32.TemplnoteBlocksClipboardFormat, Encoding.UTF8.GetBytes(templnoteJson))
        });
    }

    private static string BuildCfHtml(string fragment)
    {
        const string headerTemplate =
            "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\n" +
            "StartFragment:0000000000\r\nEndFragment:0000000000\r\n";
        const string open = "<html><body><!--StartFragment-->";
        const string close = "<!--EndFragment--></body></html>";
        var headerBytes = Encoding.UTF8.GetByteCount(headerTemplate);
        var openBytes = Encoding.UTF8.GetByteCount(open);
        var fragmentBytes = Encoding.UTF8.GetByteCount(fragment);
        var closeBytes = Encoding.UTF8.GetByteCount(close);
        var startFragment = headerBytes + openBytes;
        var endFragment = startFragment + fragmentBytes;
        var endHtml = endFragment + closeBytes;
        var header = headerTemplate
            .Replace("0000000000", "0000000000")
            .Replace("StartHTML:0000000000", $"StartHTML:{0:D10}")
            .Replace("EndHTML:0000000000", $"EndHTML:{endHtml:D10}")
            .Replace("StartFragment:0000000000", $"StartFragment:{startFragment:D10}")
            .Replace("EndFragment:0000000000", $"EndFragment:{endFragment:D10}");
        return header + open + fragment + close;
    }

    private void CopyTextSelectionRich()
    {
        if (_document is null) return;
        if (HasCrossBlockSelection)
        {
            var text = string.Join("\n", SelectionSegments()
                .Where(s => s.End > s.Start)
                .Select(s => BlockById(s.Id)!.Text[s.Start..s.End]));
            var tn = new JsonObject { ["format"] = "templnote-selection", ["version"] = 1, ["text"] = text };
            SetRichClipboard(text, "<p>" + InlineToHtml(text, Array.Empty<BlockSpan>()) + "</p>", tn.ToJsonString());
            return;
        }

        var block = BlockById(_focusedBlockId);
        if (block is null) return;
        var s = Math.Clamp(SelStart, 0, block.Text.Length);
        var e = Math.Clamp(SelEnd, s, block.Text.Length);
        var selected = block.Text[s..e];
        var subSpans = block.EngineSpans
            .Where(sp => sp.End > s && sp.Start < e)
            .Select(sp => new BlockSpan(sp.Kind, sp.Value,
                Math.Max(sp.Start, s) - s, Math.Min(sp.End, e) - s))
            .ToList();
        var tn2 = new JsonObject { ["format"] = "templnote-selection", ["version"] = 1, ["text"] = selected };
        SetRichClipboard(selected, "<p>" + InlineToHtml(selected, subSpans) + "</p>", tn2.ToJsonString());
    }

    private void CutTextSelectionRich()
    {
        CopyTextSelectionRich();
        if (_document is null) return;
        if (DeleteSelectionWithCrossBlock()) return;
        var block = BlockById(_focusedBlockId);
        if (block is null) return;
        var s = Math.Clamp(SelStart, 0, block.Text.Length);
        var e = Math.Clamp(SelEnd, s, block.Text.Length);
        if (e > s) _document.SetBlockText(block, block.Text.Remove(s, e - s));
        _caretIndex = _selectionAnchor = s;
    }

    private void CopyBlocksRich(IReadOnlyList<string> blockIds, bool cut)
    {
        if (_document is null) return;
        var doc = _document.Host.Session.Document;
        var ordered = doc.Blocks.Where(b => blockIds.Contains(b.Id)).ToList();
        if (ordered.Count == 0) return;
        var jsonBlocks = ordered.Select(b => b.ToJson()).ToList();
        var arr = new JsonArray();
        foreach (var json in jsonBlocks) arr.Add(json.DeepClone());
        var markdown = MarkdownExporter.ToMarkdown(arr);
        var html = BlocksToHtml(jsonBlocks);
        var tn = new JsonObject { ["format"] = "templnote-blocks", ["version"] = 1, ["blocks"] = arr.DeepClone() };
        SetRichClipboard(markdown, html, tn.ToJsonString());

        if (cut)
        {
            _document.BeginUndoGroup();
            try
            {
                foreach (var block in ordered) _document.RemoveBlock(block.Id);
            }
            finally { _document.EndUndoGroup(); }
            _selectedBlockIds.Clear();
            var remaining = _document.Blocks;
            _focusedBlockId = remaining.FirstOrDefault()?.Id ?? string.Empty;
            _caretIndex = _selectionAnchor = 0;
            _selectionAnchorBlockId = _focusedBlockId;
        }
    }

    private void PasteRich()
    {
        if (_document is null) return;
        var hwnd = Program.WindowHandle;
        var replacingBlocks = _selectedBlockIds.Count > 0;

        // 1) Our own block clipboard (full fidelity: types, spans, nesting).
        if (Win32.IsClipboardFormatAvailable(Win32.TemplnoteBlocksClipboardFormat))
        {
            var bytes = Win32.GetClipboardBytes(hwnd, Win32.TemplnoteBlocksClipboardFormat);
            if (bytes is not null)
            {
                try
                {
                    if (JsonNode.Parse(Encoding.UTF8.GetString(bytes)) is JsonObject obj)
                    {
                        var format = Json.Str(Json.Get(obj, "format"));
                        if (format == "templnote-blocks" && Json.Get(obj, "blocks") is JsonArray arr)
                        {
                            var parsed = new List<Block>();
                            foreach (var node in arr)
                            {
                                if (node is JsonObject bo && Block.FromJson(bo) is { } pb) parsed.Add(pb);
                            }
                            if (parsed.Count > 0)
                            {
                                var idMap = new Dictionary<string, string>(StringComparer.Ordinal);
                                foreach (var p in parsed) idMap[p.Id] = Guid.NewGuid().ToString("D");
                                var focusParent = BlockById(_focusedBlockId)?.ParentId ?? string.Empty;
                                var clones = parsed.Select(p =>
                                {
                                    var c = p.Clone();
                                    c.Id = idMap[p.Id];
                                    c.ParentId = idMap.TryGetValue(p.ParentId, out var np) ? np : focusParent;
                                    return c;
                                }).ToList();
                                if (replacingBlocks) DeleteSelectedBlocksForPaste();
                                var firstId = _document.InsertBlockClones(clones, _focusedBlockId);
                                if (firstId.Length > 0) FocusBlock(firstId, 0);
                                return;
                            }
                        }
                        else if (format == "templnote-selection")
                        {
                            if (replacingBlocks) DeleteSelectedBlocksForPaste();
                            PasteTextSmart(Json.Str(Json.Get(obj, "text")));
                            return;
                        }
                    }
                }
                catch { /* fall through to system formats */ }
            }
        }

        // 2) Clipboard files (Explorer copy).
        var files = Win32.GetClipboardFiles(hwnd);
        if (files.Length > 0)
        {
            if (replacingBlocks) DeleteSelectedBlocksForPaste();
            InsertClipboardFiles(files);
            return;
        }

        // 3) Clipboard image.
        if (Win32.TryGetClipboardImageBmpBytes(hwnd, out var bmpBytes))
        {
            var rel = MediaAssetHelper.SaveBytesToAssets(bmpBytes, ".bmp", _document.DocumentPath);
            if (!string.IsNullOrEmpty(rel))
            {
                if (replacingBlocks) DeleteSelectedBlocksForPaste();
                _document.AddBlock("image", _focusedBlockId);
                var created = BlockById(_document.LastInsertedBlockId);
                if (created is not null)
                {
                    _document.SetImageSource(created.Id, rel);
                    FocusBlock(created.Id, 0);
                }
                return;
            }
        }

        // 4) HTML from browsers etc. → Markdown → typed blocks.
        if (Win32.IsClipboardFormatAvailable(Win32.HtmlClipboardFormat))
        {
            var fragment = ExtractCfHtmlFragment(Win32.GetClipboardBytes(hwnd, Win32.HtmlClipboardFormat));
            if (!string.IsNullOrWhiteSpace(fragment))
            {
                var markdown = HtmlToMarkdown.Convert(fragment);
                if (!string.IsNullOrWhiteSpace(markdown))
                {
                    if (replacingBlocks) DeleteSelectedBlocksForPaste();
                    PasteTextSmart(markdown);
                    return;
                }
            }
        }

        // 5) Plain text (URLs get link/bookmark treatment, multi-line splits).
        var clip = Win32.GetClipboardText(hwnd);
        if (string.IsNullOrEmpty(clip)) return;
        if (replacingBlocks) DeleteSelectedBlocksForPaste();
        PasteTextSmart(clip);
    }

    private void DeleteSelectedBlocksForPaste()
    {
        if (_document is null || _selectedBlockIds.Count == 0) return;
        var list = _document.Blocks.ToList();
        var index = list.FindIndex(b => _selectedBlockIds.Contains(b.Id));
        _document.BeginUndoGroup();
        try
        {
            foreach (var id in _selectedBlockIds.ToList())
                _document.RemoveBlock(id);
        }
        finally { _document.EndUndoGroup(); }
        _selectedBlockIds.Clear();
        var blocks = _document.Blocks;
        _focusedBlockId = blocks.Count == 0
            ? string.Empty
            : blocks[Math.Clamp(index < 0 ? 0 : index, 0, blocks.Count - 1)].Id;
        _caretIndex = _selectionAnchor = 0;
        _selectionAnchorBlockId = _focusedBlockId;
    }

    private void PasteTextSmart(string clip)
    {
        if (_document is null) return;
        var trimmed = clip.Trim();
        var block = BlockById(_focusedBlockId);
        var isUrl = Uri.TryCreate(trimmed, UriKind.Absolute, out var uri)
                    && (uri.Scheme == "http" || uri.Scheme == "https")
                    && !trimmed.Contains(' ')
                    && uri.Host.Contains('.');
        if (isUrl && block is not null)
        {
            if (HasSelection && !HasCrossBlockSelection)
            {
                _document.ApplyLink(block.Id, SelStart, SelEnd, trimmed);
                return;
            }
            if (!HasSelection && !HasCrossBlockSelection && block.Text.Length == 0 && block.Type == "paragraph")
            {
                _document.SetBlockType(block.Id, "bookmark", 0);
                _document.SetBlockMetadata(block.Id, "url", trimmed);
                _document.SetBlockMetadata(block.Id, "title", trimmed);
                _ = MediaAsyncHelpers.FetchAndApplyBookmarkAsync(_document, block.Id, trimmed, SynchronizationContext.Current);
                return;
            }
        }

        if (HasCrossBlockSelection) DeleteSelectionWithCrossBlock();
        var (focusId, caret) = _document.PasteMultilineText(_focusedBlockId, SelStart, SelEnd, clip);
        _focusedBlockId = focusId;
        _caretIndex = _selectionAnchor = caret;
        _selectionAnchorBlockId = focusId;
        _scrollToFocusedBlock = true;
    }

    private void InsertClipboardFiles(string[] files)
    {
        if (_document is null) return;
        var afterId = _focusedBlockId;
        string? firstInserted = null;
        _document.BeginUndoGroup();
        try
        {
            foreach (var file in files)
            {
                if (!File.Exists(file)) continue;
                var ext = Path.GetExtension(file).ToLowerInvariant();
                var isImage = ext is ".png" or ".jpg" or ".jpeg" or ".gif" or ".webp" or ".bmp";
                string? createdId = null;
                if (isImage)
                {
                    var rel = MediaAssetHelper.SaveBytesToAssets(File.ReadAllBytes(file), ext, _document.DocumentPath);
                    if (string.IsNullOrEmpty(rel)) continue;
                    _document.AddBlock("image", afterId);
                    createdId = _document.LastInsertedBlockId;
                    if (createdId.Length > 0) _document.SetImageSource(createdId, rel);
                }
                else
                {
                    _document.AddBlock("file", afterId);
                    createdId = _document.LastInsertedBlockId;
                    if (createdId.Length > 0)
                    {
                        _document.SetBlockMetadata(createdId, "url", Path.GetFileName(file));
                        _document.SetBlockMetadata(createdId, "title", Path.GetFileName(file));
                    }
                }
                if (createdId is { Length: > 0 })
                {
                    afterId = createdId;
                    firstInserted ??= createdId;
                }
            }
        }
        finally { _document.EndUndoGroup(); }

        if (firstInserted is not null) FocusBlock(firstInserted, 0);
    }

    private static string? ExtractCfHtmlFragment(byte[]? bytes)
    {
        if (bytes is null || bytes.Length == 0) return null;
        var s = Encoding.UTF8.GetString(bytes);
        const string startMark = "<!--StartFragment-->";
        const string endMark = "<!--EndFragment-->";
        var start = s.IndexOf(startMark, StringComparison.Ordinal);
        var end = s.IndexOf(endMark, StringComparison.Ordinal);
        if (start < 0 || end < 0 || end < start) return null;
        return s[(start + startMark.Length)..end];
    }

    private static string EscapeXml(string text)
        => text.Replace("&", "&amp;", StringComparison.Ordinal)
               .Replace("<", "&lt;", StringComparison.Ordinal)
               .Replace(">", "&gt;", StringComparison.Ordinal);

    private static string EscapeAttr(string text)
        => EscapeXml(text).Replace("\"", "&quot;", StringComparison.Ordinal);

    private static string InlineToHtml(string raw, IReadOnlyList<BlockSpan> spans)
    {
        var relevant = spans
            .Where(s => s.Kind is BlockSpan.Color or BlockSpan.Highlight or BlockSpan.Link)
            .ToList();
        if (relevant.Count == 0) return ApplyInlineMarkdown(EscapeXml(raw));

        var points = new SortedSet<int> { 0, raw.Length };
        foreach (var span in relevant)
        {
            points.Add(Math.Clamp(span.Start, 0, raw.Length));
            points.Add(Math.Clamp(span.End, 0, raw.Length));
        }
        var ordered = points.ToList();
        var sb = new StringBuilder();
        for (var i = 0; i < ordered.Count - 1; ++i)
        {
            var start = ordered[i];
            var end = ordered[i + 1];
            if (end <= start) continue;
            var active = relevant
                .Where(s => s.Start <= start && s.End >= end)
                .OrderBy(s => s.Start).ThenByDescending(s => s.End)
                .ToList();
            var segment = ApplyInlineMarkdown(EscapeXml(raw[start..end]));
            foreach (var span in active)
            {
                segment = span.Kind switch
                {
                    BlockSpan.Color => $"<span style=\"color:{ColorCss(span.Value)}\">{segment}</span>",
                    BlockSpan.Highlight => $"<mark>{segment}</mark>",
                    BlockSpan.Link => $"<a href=\"{EscapeAttr(span.Value)}\">{segment}</a>",
                    _ => segment
                };
            }
            sb.Append(segment);
        }
        return sb.ToString();
    }

    private static string ApplyInlineMarkdown(string escaped)
    {
        var s = escaped;
        s = Regex.Replace(s, @"\*\*([^*]+)\*\*", "<strong>$1</strong>");
        s = Regex.Replace(s, @"~~([^~]+)~~", "<del>$1</del>");
        s = Regex.Replace(s, @"`([^`]+)`", "<code>$1</code>");
        s = Regex.Replace(s, @"\[([^\]]+)\]\(([^)\s]+)\)", "<a href=\"$2\">$1</a>");
        s = Regex.Replace(s, @"==([^=]+)==", "<mark>$1</mark>");
        s = Regex.Replace(s, @"\*([^*\n]+)\*", "<em>$1</em>");
        return s;
    }

    private string BlocksToHtml(IReadOnlyList<JsonObject> blocks)
    {
        var sb = new StringBuilder();
        var inUl = false;
        var inOl = false;
        void CloseLists()
        {
            if (inUl) { sb.Append("</ul>"); inUl = false; }
            if (inOl) { sb.Append("</ol>"); inOl = false; }
        }

        foreach (var block in blocks)
        {
            var type = Json.Str(Json.Get(block, "type"));
            var text = Json.Str(Json.Get(block, "text"));
            var metadata = Json.Get(block, "metadata") as JsonObject;
            IReadOnlyList<BlockSpan> spans = metadata is null
                ? Array.Empty<BlockSpan>()
                : BlockSpanOps.Parse(Json.ToVariant(Json.Get(metadata, BlockSpan.MetadataKey)));
            var inline = InlineToHtml(text, spans).Replace("\n", "<br>", StringComparison.Ordinal);

            switch (type)
            {
                case "heading":
                {
                    CloseLists();
                    var level = Math.Clamp(Json.Int(Json.Get(block, "headingLevel"), 1), 1, 6);
                    sb.Append($"<h{level}>{inline}</h{level}>");
                    break;
                }
                case "bullet":
                case "toggle":
                    if (!inUl) { CloseLists(); sb.Append("<ul>"); inUl = true; }
                    sb.Append($"<li>{inline}</li>");
                    break;
                case "todo":
                {
                    if (!inUl) { CloseLists(); sb.Append("<ul>"); inUl = true; }
                    var box = Json.Bool(Json.Get(metadata, "checked")) ? "☑ " : "☐ ";
                    sb.Append($"<li>{box}{inline}</li>");
                    break;
                }
                case "numberedList":
                    if (!inOl) { CloseLists(); sb.Append("<ol>"); inOl = true; }
                    sb.Append($"<li>{inline}</li>");
                    break;
                case "quote":
                    CloseLists();
                    sb.Append($"<blockquote><p>{inline}</p></blockquote>");
                    break;
                case "code":
                    CloseLists();
                    sb.Append($"<pre>{EscapeXml(text)}</pre>");
                    break;
                case "divider":
                    CloseLists();
                    sb.Append("<hr>");
                    break;
                case "callout":
                {
                    CloseLists();
                    var kind = Json.Str(Json.Get(metadata, "calloutType"));
                    if (kind.Length == 0) kind = "NOTE";
                    sb.Append($"<blockquote><p><strong>{EscapeXml(kind.ToUpperInvariant())}:</strong> {inline}</p></blockquote>");
                    break;
                }
                case "image":
                    CloseLists();
                    sb.Append($"<p><img src=\"{EscapeAttr(Json.Str(Json.Get(metadata, "imageSource")))}\" alt=\"{EscapeAttr(text)}\"></p>");
                    break;
                case "table":
                    CloseLists();
                    sb.Append(HtmlTable(metadata));
                    break;
                case "bookmark":
                case "embed":
                case "file":
                case "audio":
                case "video":
                {
                    CloseLists();
                    var url = Json.Str(Json.Get(metadata, "url"));
                    var title = Json.Str(Json.Get(metadata, "title"));
                    if (url.Length > 0)
                        sb.Append($"<p><a href=\"{EscapeAttr(url)}\">{EscapeXml(title.Length > 0 ? title : url)}</a></p>");
                    else if (text.Length > 0)
                        sb.Append($"<p>{inline}</p>");
                    break;
                }
                default:
                    CloseLists();
                    if (text.Length > 0) sb.Append($"<p>{inline}</p>");
                    break;
            }
        }
        CloseLists();
        return sb.ToString();
    }

    private static string HtmlTable(JsonObject? metadata)
    {
        var table = Json.Get(metadata, "table") as JsonObject;
        if (table is null) return string.Empty;
        var columns = Json.Get(table, "columns") as JsonArray;
        var rows = Json.Get(table, "rows") as JsonArray;
        if (columns is null || rows is null || columns.Count == 0) return string.Empty;
        var ids = columns.OfType<JsonObject>().Select(c => Json.Str(Json.Get(c, "id"))).ToList();
        var sb = new StringBuilder("<table>");
        var first = true;
        foreach (var rowNode in rows)
        {
            if (rowNode is not JsonObject row) continue;
            var cells = Json.Get(row, "cells") as JsonObject;
            sb.Append("<tr>");
            foreach (var id in ids)
            {
                var value = cells is null ? string.Empty : Json.Str(Json.Get(cells, id));
                var tag = first ? "th" : "td";
                sb.Append($"<{tag}>{ApplyInlineMarkdown(EscapeXml(value))}</{tag}>");
            }
            sb.Append("</tr>");
            first = false;
        }
        sb.Append("</table>");
        return sb.ToString();
    }

    private static string ColorCss(string name) => name switch
    {
        "gray" => "#9CA3AF",
        "brown" => "#B45309",
        "orange" => "#EA580C",
        "yellow" => "#CA8A04",
        "green" => "#16A34A",
        "blue" => "#2563EB",
        "purple" => "#9333EA",
        "pink" => "#DB2777",
        "red" => "#DC2626",
        _ => "#DC2626"
    };

    private static GpuColor WithAlpha(GpuColor color, float alpha)
        => new(color.R, color.G, color.B, alpha);

    internal static GpuColor Phase0ColorBrush(string name) => name switch
    {
        "gray" => GpuColor.FromHex(0x9CA3AF),
        "brown" => GpuColor.FromHex(0xB45309),
        "orange" => GpuColor.FromHex(0xEA580C),
        "yellow" => GpuColor.FromHex(0xCA8A04),
        "green" => GpuColor.FromHex(0x16A34A),
        "blue" => GpuColor.FromHex(0x2563EB),
        "purple" => GpuColor.FromHex(0x9333EA),
        "pink" => GpuColor.FromHex(0xDB2777),
        _ => GpuColor.FromHex(0xDC2626)
    };

    // ---- Drag into containers ----

    private (string ParentId, int Dest) ResolveDropTarget(string draggingId, float pointerY)
    {
        if (_document is null) return (string.Empty, 0);
        var blocks = _document.Blocks.ToList();
        BlockViewModel? ById(string id) => blocks.FirstOrDefault(b => b.Id == id);
        bool IsDescendantOf(string candidateId, string ancestorId)
        {
            var current = ById(candidateId);
            var guard = 0;
            while (current is not null && current.ParentId.Length > 0 && guard++ < 32)
            {
                if (current.ParentId == ancestorId) return true;
                current = ById(current.ParentId);
            }
            return false;
        }
        bool CanParent(string parentId)
            => parentId.Length == 0 || (parentId != draggingId && !IsDescendantOf(parentId, draggingId));
        int ChildCount(string parentId) => blocks.Count(b => b.ParentId == parentId);

        BlockHitBox? hit = null;
        foreach (var hb in _blockHitBoxes)
        {
            if (pointerY >= hb.RowRect.Y && pointerY <= hb.RowRect.Y + hb.RowRect.Height)
                hit = hb;
        }
        if (hit is null) return (string.Empty, ChildCount(string.Empty));

        var target = hit.Block;
        if (target.Type == "toggle" && CanParent(target.Id))
            return (target.Id, ChildCount(target.Id));
        if (target.Type == "column" && CanParent(target.Id))
            return (target.Id, ChildCount(target.Id));
        if (target.Type == "columns" && CanParent(target.Id))
        {
            var column = blocks.FirstOrDefault(b => b.ParentId == target.Id && b.Type == "column");
            if (column is not null && CanParent(column.Id))
                return (column.Id, ChildCount(column.Id));
        }
        if (target.ParentId.Length > 0)
        {
            var parent = ById(target.ParentId);
            if (parent is not null && parent.Type is "toggle" or "column" && CanParent(parent.Id))
            {
                var siblings = blocks.Where(b => b.ParentId == parent.Id).ToList();
                var index = siblings.FindIndex(b => b.Id == target.Id);
                var belowMid = pointerY > hit.RowRect.Y + hit.RowRect.Height / 2f;
                return (parent.Id, Math.Clamp(index + (belowMid ? 1 : 0), 0, siblings.Count));
            }
        }

        var dest = 0;
        foreach (var hb in _blockHitBoxes)
        {
            if (hb.Block.ParentId.Length == 0 && hb.DocIndex < hit.DocIndex) ++dest;
        }
        if (target.ParentId.Length == 0 && pointerY > hit.RowRect.Y + hit.RowRect.Height / 2f) ++dest;
        return (string.Empty, dest);
    }

    // ---- Autolink on space ----

    private bool TryAutolinkTokenOnSpace(BlockViewModel block)
    {
        if (_document is null) return false;
        var text = block.Text;
        var end = _caretIndex;
        if (end <= 0 || end > text.Length) return false;
        var start = end;
        while (start > 0 && !char.IsWhiteSpace(text[start - 1])) --start;
        var token = text[start..end];
        if (token.Length < 4) return false;

        // Trim trailing sentence punctuation out of the link target.
        var trim = 0;
        while (token.Length - trim > 4 && ".,;:!?".Contains(token[^(1 + trim)])) ++trim;
        string? href = null;
        var core = trim > 0 ? token[..^trim] : token;
        if (Uri.TryCreate(core, UriKind.Absolute, out var uri)
            && (uri.Scheme == "http" || uri.Scheme == "https") && uri.Host.Contains('.'))
            href = core;
        else if (core.StartsWith("www.", StringComparison.OrdinalIgnoreCase) && core.Contains('.'))
            href = "https://" + core;
        else if (IsEmailToken(core))
            href = "mailto:" + core;
        if (href is null) return false;

        // Already an explicit markdown link? Leave it alone.
        if (block.Inline.Spans.Any(s => s.Format == "link" && s.RawStart <= start && s.RawEnd >= end))
            return false;

        var linked = "[" + core + "](" + href + ")";
        var suffix = trim > 0 ? token[^trim..] : string.Empty;
        var newText = text[..start] + linked + suffix + " " + text[end..];
        _document.SetBlockText(block, newText);
        _caretIndex = _selectionAnchor = start + linked.Length + suffix.Length + 1;
        _selectionAnchorBlockId = block.Id;
        return true;
    }

    private static bool IsEmailToken(string token)
    {
        var at = token.IndexOf('@');
        return at > 0 && at < token.Length - 1 && token.IndexOf('.', at) > at && !token.Contains(' ');
    }

    // ---- Multiline blocks ----

    private void InsertNewlineAtCaret(BlockViewModel block)
    {
        if (_document is null) return;
        if (HasCrossBlockSelection) DeleteSelectionWithCrossBlock();
        var current = BlockById(_focusedBlockId) ?? block;
        var s = Math.Clamp(Math.Min(_caretIndex, _selectionAnchor), 0, current.Text.Length);
        var e = Math.Clamp(Math.Max(_caretIndex, _selectionAnchor), 0, current.Text.Length);
        _document.SetBlockText(current, current.Text[..s] + "\n" + current.Text[e..]);
        _caretIndex = _selectionAnchor = s + 1;
        _selectionAnchorBlockId = current.Id;
    }

    private bool TryMoveWithinMultiline(BlockViewModel block, int dir, bool shift)
    {
        var text = block.Text;
        var pos = Math.Clamp(_caretIndex, 0, text.Length);
        var lineStart = pos == 0 ? 0 : text.LastIndexOf('\n', pos - 1) + 1;
        var col = pos - lineStart;
        int target;
        if (dir > 0)
        {
            var nl = text.IndexOf('\n', pos);
            if (nl < 0) return false;
            var nextStart = nl + 1;
            var nextEnd = text.IndexOf('\n', nextStart);
            if (nextEnd < 0) nextEnd = text.Length;
            target = Math.Min(nextStart + col, nextEnd);
        }
        else
        {
            if (lineStart == 0) return false;
            var prevEnd = lineStart - 1;
            var prevStart = prevEnd == 0 ? 0 : text.LastIndexOf('\n', prevEnd - 1) + 1;
            target = Math.Min(prevStart + col, prevEnd);
        }
        _caretIndex = target;
        if (!shift) _selectionAnchor = target;
        return true;
    }

    private void DrawCodeLineNumbers(GpuDevice gpu, TextLayoutCache cache, BlockViewModel block, nint layout, float textX, float y, ThemePalette theme)
    {
        if (block.Type != "code" || !block.Text.Contains('\n')) return;
        var lines = block.Text.Split('\n');
        var rawPos = 0;
        for (var i = 0; i < lines.Length; ++i)
        {
            var dispPos = (uint)Math.Clamp(block.Inline.ToDisplay(Math.Clamp(rawPos, 0, block.Text.Length)), 0, block.DisplayText.Length);
            if (DWriteCom.HitTestTextPosition(layout, dispPos, false, out _, out var ly, out var lm) >= 0)
            {
                GpuDraw.DrawText(gpu, cache, (i + 1).ToString(),
                    new GpuRect(textX - 24f, y + ly, 18f, Math.Max(14f, lm.Height)), theme.TextMuted, 9.5f);
            }
            rawPos += lines[i].Length + 1;
        }
    }

    // ---- Navigation helpers ----

    private void HandleSelectAll(BlockViewModel block)
    {
        if (_document is null) return;
        if (HasCrossBlockSelection || _selectedBlockIds.Count > 0)
        {
            _selectionAnchorBlockId = null;
            _selectedBlockIds.Clear();
            _selectionAnchor = _caretIndex;
            return;
        }
        if (HasSelection && SelStart == 0 && SelEnd >= block.Text.Length)
        {
            foreach (var b in _document.Blocks) _selectedBlockIds.Add(b.Id);
            return;
        }
        _selectionAnchor = 0;
        _caretIndex = block.Text.Length;
    }

    private void JumpToDocumentEdge(bool first, bool extend)
    {
        if (_document is null) return;
        var blocks = _document.Blocks;
        var target = first
            ? blocks.FirstOrDefault(b => b.IsEditable)
            : blocks.LastOrDefault(b => b.IsEditable);
        if (target is null) return;
        if (extend) BeginCrossSelectionIfNeeded();
        else _selectionAnchorBlockId = null;
        _focusedBlockId = target.Id;
        _caretIndex = first ? 0 : target.Text.Length;
        if (!extend) _selectionAnchor = _caretIndex;
        _scrollToFocusedBlock = true;
    }

    private void PageJump(int dir, bool extend)
    {
        if (_document is null) return;
        var blocks = _document.Blocks.ToList();
        var current = blocks.FindIndex(b => b.Id == _focusedBlockId);
        if (current < 0) current = 0;
        var pageSize = Math.Max(1, _blockHitBoxes.Count);
        var targetIndex = Math.Clamp(current + dir * pageSize, 0, Math.Max(0, blocks.Count - 1));
        BlockViewModel? target = null;
        if (dir > 0)
        {
            for (var i = targetIndex; i < blocks.Count && target is null; ++i) if (blocks[i].IsEditable) target = blocks[i];
            for (var i = targetIndex; i >= 0 && target is null; --i) if (blocks[i].IsEditable) target = blocks[i];
        }
        else
        {
            for (var i = targetIndex; i >= 0 && target is null; --i) if (blocks[i].IsEditable) target = blocks[i];
            for (var i = targetIndex; i < blocks.Count && target is null; ++i) if (blocks[i].IsEditable) target = blocks[i];
        }
        if (target is null) return;
        if (extend) BeginCrossSelectionIfNeeded();
        else _selectionAnchorBlockId = null;
        _focusedBlockId = target.Id;
        _caretIndex = Math.Clamp(_caretIndex, 0, target.Text.Length);
        if (!extend) _selectionAnchor = _caretIndex;
        _scrollToFocusedBlock = true;
    }

    private void MoveFocusedBlockSibling(int dir)
    {
        if (_document is null) return;
        var moved = false;
        if (_selectedBlockIds.Count > 0)
        {
            var ids = _document.Blocks.Where(b => _selectedBlockIds.Contains(b.Id)).Select(b => b.Id).ToList();
            if (dir < 0) ids.Reverse();
            foreach (var id in ids) moved = _document.MoveBlockSibling(id, dir) || moved;
        }
        else
        {
            moved = _document.MoveBlockSibling(_focusedBlockId, dir);
        }
        if (!moved) _document.Status = "Block cannot move further.";
    }

    // ---- Link prompt (create + edit/unlink) ----

    private int _linkEditSpanStart = -1;
    private int _linkEditSpanEnd = -1;

    private void OpenLinkPrompt()
    {
        _linkEditSpanStart = -1;
        _linkEditSpanEnd = -1;
        _linkUrlInput = string.Empty;
        var block = BlockById(_focusedBlockId);
        if (block is not null && HasSelection && !HasCrossBlockSelection)
        {
            var span = block.Inline.Spans.FirstOrDefault(
                s => s.Format == "link" && SelStart >= s.RawStart && SelEnd <= s.RawEnd);
            if (span is not null && span.RawEnd <= block.Text.Length)
            {
                var raw = block.Text[span.RawStart..span.RawEnd];
                var mid = raw.IndexOf("](", StringComparison.Ordinal);
                if (mid > 0)
                {
                    _linkEditSpanStart = span.RawStart;
                    _linkEditSpanEnd = span.RawEnd;
                    _linkUrlInput = raw[(mid + 2)..^1];
                }
            }
        }
        _linkInputOpen = true;
    }

    private void CommitLinkPrompt()
    {
        _linkInputOpen = false;
        if (_document is null) return;
        var block = BlockById(_focusedBlockId);
        if (block is null) return;

        if (_linkEditSpanStart >= 0 && _linkEditSpanEnd > _linkEditSpanStart && _linkEditSpanEnd <= block.Text.Length)
        {
            var raw = block.Text[_linkEditSpanStart.._linkEditSpanEnd];
            var mid = raw.IndexOf("](", StringComparison.Ordinal);
            if (mid > 0)
            {
                var label = raw[1..mid];
                var url = _linkUrlInput.Trim();
                var replacement = url.Length == 0
                    ? label
                    : "[" + label + "](" + url.Replace("(", "%28", StringComparison.Ordinal).Replace(")", "%29", StringComparison.Ordinal) + ")";
                _document.SetBlockText(block,
                    block.Text[.._linkEditSpanStart] + replacement + block.Text[_linkEditSpanEnd..]);
                _caretIndex = _selectionAnchor = _linkEditSpanStart + replacement.Length;
            }
            _linkEditSpanStart = -1;
            _linkEditSpanEnd = -1;
            return;
        }
        _document.ApplyLink(_focusedBlockId, SelStart, SelEnd, _linkUrlInput);
    }

    // ---- Selection toolbar link button (colors live in the block menu now) ----

    private float RenderSpanToolbarButtons(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons,
        GpuRect barRect, float bx, ThemePalette theme, bool interactive, BlockViewModel? focusedBlock)
    {
        if (_document is null || focusedBlock is null) return bx;
        var y = barRect.Y + 4f;
        var linkRect = new GpuRect(bx, y, 28f, 26f);
        var linkActive = focusedBlock.Inline.Spans.Any(
            s => s.Format == "link" && s.RawEnd > SelStart && s.RawStart < SelEnd);
        GpuDraw.FillInteractiveSurface(gpu, linkRect, 4f, theme, linkActive, linkRect.Contains(_hoverX, _hoverY) ? 1f : 0f);
        icons.DrawIcon("ic_fluent_link_16_regular.svg", linkRect.X + 6f, linkRect.Y + 5f, 16f,
            linkActive ? theme.Accent : theme.TextPrimary);
        if (interactive)
            _overlayTargets.Add((linkRect, () => OpenLinkPrompt()));
        return bx + 32f;
    }

    // ---- Highlight rects + spellcheck squiggles ----

    private readonly WindowsSpellChecker _spellChecker = new();
    private readonly Dictionary<string, (string Text, List<(int Start, int Length)> Errors)> _spellCache =
        new(StringComparer.Ordinal);

    private List<(int Start, int Length)> GetSpellErrors(BlockViewModel block)
    {
        if (!Preferences.Instance.SpellCheckEnabled || !_spellChecker.Available) return new List<(int, int)>();
        if (block.Type is "code" or "math" or "diagram" or "chart" or "frontmatter" or "table" or "image" or "divider")
            return new List<(int, int)>();
        var text = block.DisplayText;
        if (text.Length == 0) return new List<(int, int)>();
        if (_spellCache.TryGetValue(block.Id, out var cached) && cached.Text == text) return cached.Errors;
        var errors = _spellChecker.Check(text);
        _spellCache[block.Id] = (text, errors);
        return errors;
    }

    private (string Word, int RawStart, int RawEnd)? GetMisspelledWordAtCaret(BlockViewModel block)
    {
        if (block.Id != _focusedBlockId) return null;
        var errors = GetSpellErrors(block);
        if (errors.Count == 0) return null;
        var dispCaret = block.Inline.ToDisplay(Math.Clamp(_caretIndex, 0, block.Text.Length));
        foreach (var (start, length) in errors)
        {
            if (dispCaret < start || dispCaret > start + length) continue;
            var safeLength = Math.Min(length, block.DisplayText.Length - start);
            if (safeLength <= 0) return null;
            return (block.DisplayText.Substring(start, safeLength),
                block.Inline.ToRaw(start), block.Inline.ToRaw(start + safeLength));
        }
        return null;
    }

    private void DrawHighlightRects(GpuDevice gpu, nint layout, float x, float y, float maxWidth, BlockViewModel block, ThemePalette theme)
    {
        var pLen = FocusedSyntaxPrefix(block).Length;
        var tint = theme.IsDark ? GpuColor.FromHex(0xEAB308, 0.32f) : GpuColor.FromHex(0xFDE68A, 0.85f);
        foreach (var run in block.Inline.Runs)
        {
            if (run.Format is not { } fmt) continue;
            string? hlColor;
            if (fmt == "highlight") hlColor = string.Empty;
            else if (fmt.StartsWith("highlight:", StringComparison.Ordinal)) hlColor = fmt["highlight:".Length..];
            else continue;

            var runTint = string.IsNullOrEmpty(hlColor)
                ? tint
                : WithAlpha(Phase0ColorBrush(hlColor), theme.IsDark ? 0.45f : 0.55f);
            DrawSelectionHighlight(gpu, layout, x, y, maxWidth,
                (uint)(pLen + run.Start), (uint)(pLen + run.Start + run.Length),
                pLen + block.DisplayText.Length, runTint);
        }
    }

    private void DrawSpellSquiggles(GpuDevice gpu, nint layout, float x, float y, BlockViewModel block)
    {
        var errors = GetSpellErrors(block);
        if (errors.Count == 0) return;
        var pLen = FocusedSyntaxPrefix(block).Length;
        var red = GpuColor.FromHex(0xEF4444, 0.9f);
        var drawn = 0;
        foreach (var (start, length) in errors)
        {
            if (++drawn > 48) break;
            var dispStart = (uint)Math.Clamp(pLen + start, 0, pLen + block.DisplayText.Length);
            var dispEnd = (uint)Math.Clamp(pLen + start + length, 0, pLen + block.DisplayText.Length);
            if (DWriteCom.HitTestTextPosition(layout, dispStart, false, out var x1, out var y1, out var m1) < 0) continue;
            if (DWriteCom.HitTestTextPosition(layout, dispEnd, false, out var x2, out var y2, out _) < 0) continue;
            if (Math.Abs(y2 - y1) > 1f) continue;
            var baseY = y + y1 + Math.Max(m1.Height - 2f, 1f);
            var toggle = false;
            for (var fx = x1; fx < x2; fx += 3f)
            {
                var nextX = Math.Min(fx + 3f, x2);
                var dy = toggle ? 1.1f : 0f;
                var dy2 = toggle ? 0f : 1.1f;
                GpuDraw.DrawLine(gpu, x + fx, baseY + dy, x + nextX, baseY + dy2, red, 1f);
                toggle = !toggle;
            }
        }
    }

    // ---- Overlay rendering entry point ----

    private void RenderPhase0Overlays(GpuDevice gpu, TextLayoutCache cache, SvgIconCache icons, GpuRect bounds, ThemePalette theme, bool interactive)
    {
        if (_blockMenuOpen)
        {
            RenderBlockMenu(gpu, cache, bounds, theme, interactive);
            UpdateSubmenuHover();
            if (_turnIntoOpen) RenderTurnIntoSubmenu(gpu, cache, bounds, theme, interactive);
            if (_colorOpen) RenderColorSubmenu(gpu, cache, bounds, theme, interactive);
        }
        if (_findOpen) RenderFindBar(gpu, cache, bounds, theme, interactive);
        if (_commentComposerOpen) RenderCommentComposer(gpu, cache, bounds, theme, interactive);
        if (_commentsPanelOpen) RenderCommentsPanel(gpu, cache, bounds, theme, interactive);
    }

    // ---- UI Automation host ----

    private volatile EditorAutomationSnapshot? _automationSnapshot;
    private DocumentSessionViewModel? _automationWiredDoc;
    private DocumentSessionViewModel? _automationDocRef;
    private long _automationGeneration = 1;
    private string? _automationSignature;
    private string? _lastAnnouncedFocusBlockId;
    private readonly object _automationGate = new();
    private (string FirstId, int FirstOffset, string LastId, int LastOffset)? _pendingAutomationSelection;
    private string? _pendingAutomationScroll;

    public EditorAutomationSnapshot? AutomationSnapshot => _automationSnapshot;

    private void WireAutomationSnapshot(DocumentSessionViewModel? doc)
    {
        if (_automationWiredDoc is not null)
            _automationWiredDoc.BlocksSynced -= OnAutomationBlocksSynced;
        _automationWiredDoc = doc;
        _automationSnapshot = null;
        _automationSignature = null;
        _lastAnnouncedFocusBlockId = null;
        _commentCounts.Clear();
        _spellCache.Clear();
        if (doc is not null)
        {
            doc.BlocksSynced += OnAutomationBlocksSynced;
            RefreshCommentCounts();
        }
    }

    private void OnAutomationBlocksSynced(DocumentSessionViewModel _) => RefreshAutomationSnapshot(force: true);

    public void RequestAutomationSelection(string firstBlockId, int firstDisplayOffset, string lastBlockId, int lastDisplayOffset)
    {
        lock (_automationGate)
            _pendingAutomationSelection = (firstBlockId, firstDisplayOffset, lastBlockId, lastDisplayOffset);
        Win32.PostMessageW(Program.WindowHandle, AutomationWakeMessage, IntPtr.Zero, IntPtr.Zero);
    }

    public void RequestAutomationScroll(string blockId)
    {
        lock (_automationGate)
            _pendingAutomationScroll = blockId;
        Win32.PostMessageW(Program.WindowHandle, AutomationWakeMessage, IntPtr.Zero, IntPtr.Zero);
    }

    public void ProcessPendingAutomationRequests()
    {
        (string FirstId, int FirstOffset, string LastId, int LastOffset)? selection = null;
        string? scroll = null;
        lock (_automationGate)
        {
            selection = _pendingAutomationSelection;
            _pendingAutomationSelection = null;
            scroll = _pendingAutomationScroll;
            _pendingAutomationScroll = null;
        }

        if (selection is { } sel && _document is not null)
        {
            var first = BlockById(sel.FirstId);
            var last = BlockById(sel.LastId);
            if (first is not null && last is not null)
            {
                _focusedBlockId = last.Id;
                _selectionAnchorBlockId = first.Id;
                _selectionAnchor = first.Inline.ToRaw(Math.Clamp(sel.FirstOffset, 0, first.DisplayText.Length));
                _anchorStampBlockId = first.Id;
                _anchorStampIndex = _selectionAnchor;
                _caretIndex = last.Inline.ToRaw(Math.Clamp(sel.LastOffset, 0, last.DisplayText.Length));
                _scrollToFocusedBlock = true;
                RefreshAutomationSnapshot(force: true);
            }
        }

        if (scroll is not null)
        {
            var hit = _blockHitBoxes.FirstOrDefault(h => h.Block.Id == scroll);
            if (hit is not null)
            {
                var dy = hit.RowRect.Y - (_lastBounds.Y + 60f);
                _scrollY = Math.Clamp(_scrollY + dy, 0f, Math.Max(0f, _maxScrollY));
                Program.Motion.SetScroll($"editor.{_instanceId}.scrollY", _scrollY);
            }
        }
    }

    public nint HandleGetObject(nint wParam, nint lParam)
    {
        if (AutomationSnapshot is null) return IntPtr.Zero;
        var provider = new EditorRootProvider(this);
        var ccw = Marshal.GetComInterfaceForObject(provider, typeof(IRawElementProviderSimple));
        try
        {
            return UiaNative.UiaReturnRawElementProvider(Program.WindowHandle, wParam, lParam, ccw);
        }
        finally
        {
            Marshal.Release(ccw);
        }
    }

    private void RefreshAutomationSnapshot(bool force = false)
    {
        var doc = _document;
        if (doc is null)
        {
            _automationSnapshot = null;
            return;
        }

        var blocks = doc.Blocks;
        var focusBlock = BlockById(_focusedBlockId);
        var signature = string.Join("\n",
            doc.DocumentPath ?? doc.CurrentTitle,
            _focusedBlockId,
            _caretIndex.ToString(),
            _selectionAnchor.ToString(),
            _selectionAnchorBlockId ?? string.Empty,
            blocks.Count.ToString(),
            focusBlock?.Text.GetHashCode().ToString() ?? string.Empty);
        if (!force && _automationSnapshot is not null && signature == _automationSignature) return;
        _automationSignature = signature;

        if (_automationDocRef is not null && !ReferenceEquals(_automationDocRef, doc))
            ++_automationGeneration;
        _automationDocRef = doc;

        var infos = new List<AutomationBlockInfo>(blocks.Count);
        var starts = new int[blocks.Count];
        var pos = 0;
        var focusedIndex = -1;
        var firstVisible = -1;
        var lastVisible = -1;
        for (var i = 0; i < blocks.Count; ++i)
        {
            var block = blocks[i];
            starts[i] = pos;
            pos += block.DisplayText.Length + 1;
            if (block.Id == _focusedBlockId) focusedIndex = i;
            var hit = _blockHitBoxes.FirstOrDefault(h => h.DocIndex == i);
            var hasRect = hit is not null;
            var rect = hit?.TextRect ?? default;
            var offscreen = !hasRect
                            || rect.Y + rect.Height < _lastBounds.Y
                            || rect.Y > _lastBounds.Y + _lastBounds.Height;
            if (!offscreen)
            {
                if (firstVisible < 0) firstVisible = i;
                lastVisible = i;
            }
            infos.Add(new AutomationBlockInfo(
                block.Id, block.DisplayText, block.Type, block.HeadingLevel,
                hasRect ? rect.X : 0, hasRect ? rect.Y : 0,
                hasRect ? rect.Width : 0, hasRect ? rect.Height : 0, offscreen));
        }
        if (firstVisible < 0 && blocks.Count > 0) { firstVisible = 0; lastVisible = blocks.Count - 1; }

        int selStartGlobal, selEndGlobal;
        var segments = SelectionSegments();
        if (segments.Count > 0 && _document is not null)
        {
            var firstSeg = segments[0];
            var lastSeg = segments[^1];
            var firstIndex = blocks.ToList().FindIndex(b => b.Id == firstSeg.Id);
            var lastIndex = blocks.ToList().FindIndex(b => b.Id == lastSeg.Id);
            var firstDisp = BlockById(firstSeg.Id)?.Inline.ToDisplay(Math.Clamp(firstSeg.Start, 0, int.MaxValue)) ?? 0;
            var lastDisp = BlockById(lastSeg.Id)?.Inline.ToDisplay(Math.Clamp(lastSeg.End, 0, int.MaxValue)) ?? 0;
            selStartGlobal = (firstIndex >= 0 ? starts[firstIndex] : 0) + firstDisp;
            selEndGlobal = (lastIndex >= 0 ? starts[lastIndex] : 0) + lastDisp;
        }
        else
        {
            var caretDisp = focusBlock is null
                ? 0
                : focusBlock.Inline.ToDisplay(Math.Clamp(_caretIndex, 0, focusBlock.Text.Length));
            selStartGlobal = selEndGlobal = (focusedIndex >= 0 ? starts[focusedIndex] : 0) + caretDisp;
        }
        if (selEndGlobal < selStartGlobal) (selStartGlobal, selEndGlobal) = (selEndGlobal, selStartGlobal);

        _automationSnapshot = new EditorAutomationSnapshot(
            doc.CurrentTitle, infos, focusedIndex, selStartGlobal, selEndGlobal,
            firstVisible, lastVisible, _automationGeneration);

        if (focusedIndex >= 0 && _focusedBlockId.Length > 0 && _focusedBlockId != _lastAnnouncedFocusBlockId)
        {
            _lastAnnouncedFocusBlockId = _focusedBlockId;
            RaiseAutomationFocus(focusedIndex);
        }
    }

    private void RaiseAutomationFocus(int index)
    {
        try
        {
            var provider = new EditorBlockProvider(this, index);
            var ccw = Marshal.GetComInterfaceForObject(provider, typeof(IRawElementProviderSimple));
            try { UiaNative.UiaRaiseAutomationEvent(ccw, UiaNative.AutomationFocusChangedEventId); }
            finally { Marshal.Release(ccw); }
        }
        catch { /* accessibility events are best-effort */ }
    }
}
