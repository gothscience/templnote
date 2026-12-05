using System.Globalization;
using System.Text.Json.Nodes;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Engine;

namespace Templnote.App.Editor;

public sealed unsafe partial class GpuEditorSurface
{
    private const string GridFluentIcon = "ic_fluent_grid_16_regular.svg";

    private readonly Dictionary<string, (DateTime At, GridQueryResult? Result)> _gridQueryCache = new(StringComparer.Ordinal);
    private int _lastSeenDbVersion = -1;
    private readonly Dictionary<string, (int Year, int Month)> _gridCalendars = new(StringComparer.Ordinal);

    // "+ Add property" and Column Property Editor popover state
    private bool _gridAddPropOpen;
    private bool _gridPropEditorOpen;
    private string _gridPopoverGridId = string.Empty;
    private string _gridPopoverPropId = string.Empty;
    private string _gridPropNameInput = string.Empty;
    private string _gridPropFormulaInput = string.Empty;
    private string _gridPropAiInput = string.Empty;
    private int _gridPropField; // 0 = name, 1 = formula, 2 = AI prompt
    private GpuRect _gridPopoverAnchor;

    // Inline row-page property value editor state
    private string? _editingRowPropId;
    private string _editingRowPropText = string.Empty;

    // Inline database title rename state
    private string? _gridRenamingId;
    private string _gridRenameInput = string.Empty;

    // "+ Add View" popover & Search bar state
    private bool _gridAddViewOpen;
    private string _gridAddViewBlockId = string.Empty;
    private string _gridAiBusyPropId = string.Empty;
    private string _gridAiStatus = string.Empty;
    private bool _gridSearchOpen;
    private string _gridSearchGridId = string.Empty;
    private readonly Dictionary<string, string> _gridSearchQueries = new(StringComparer.Ordinal);
    private readonly Dictionary<string, HashSet<string>> _gridSelectedRows = new(StringComparer.Ordinal);

    // Filter builder / sort / group / template popovers
    private bool _gridFilterOpen;
    private bool _gridSortOpen;
    private bool _gridGroupOpen;
    private bool _gridTemplateOpen;
    private string _gridActiveViewId = string.Empty;
    private List<GridFilterRule> _gridFilterDraft = new();
    private string _gridFilterConjunction = "and";
    private int _gridFilterActiveRule = -1;
    private List<GridSortRule> _gridSortDraft = new();
    private string _gridTemplateNameInput = string.Empty;
    private IReadOnlyList<GridRowView> _gridTemplateRows = Array.Empty<GridRowView>();

    // Timeline drag state
    private sealed record TimelineBar(string DocPath, GpuRect Rect, string StartPropId, string? EndPropId, DateTime Start, DateTime End, double DayWidth);
    private readonly Dictionary<string, TimelineBar> _timelineBars = new(StringComparer.Ordinal);
    private string? _timelineDragDocPath;
    private float _timelineDragStartX;
    private double _timelineDragDayWidth;
    private int _timelineDragDeltaDays;
    private string _timelineDragStartPropId = string.Empty;
    private string? _timelineDragEndPropId;
    private DateTime _timelineDragOrigStart;
    private DateTime _timelineDragOrigEnd;

    private string ActiveGridSearch
        => _gridSearchGridId.Length > 0 && _gridSearchQueries.TryGetValue(_gridSearchGridId, out var q) ? q : string.Empty;

    private void SetActiveGridSearch(string value)
    {
        if (_gridSearchGridId.Length > 0)
            _gridSearchQueries[_gridSearchGridId] = value;
    }

    private (int Year, int Month) GetCalendarState(string gridId)
        => _gridCalendars.TryGetValue(gridId, out var state)
            ? state
            : (DateTime.Today.Year, DateTime.Today.Month);

    private void SetCalendarState(string gridId, int year, int month)
        => _gridCalendars[gridId] = (year, month);

    // Inline Table cell text editor state
    private string? _gridCellDocPath;
    private string? _gridCellPropId;
    private string _gridCellText = string.Empty;
    private int _gridCellCaret;
    private int _gridCellRowIndex = -1;
    private int _gridCellColIndex = -1;
    private string _gridCellGridId = string.Empty;
    private string _gridCellViewId = string.Empty;

    private GridPropertyDefinition? ResolveGridProperty(string gridId, string propId)
    {
        if (string.IsNullOrEmpty(gridId) || string.IsNullOrEmpty(propId)) return null;
        var rec = Program.ViewModel.Grids.GetGrid(gridId);
        if (string.Equals(propId, "title", StringComparison.OrdinalIgnoreCase))
            return new GridPropertyDefinition("title", "Title", GridPropertyType.Title);
        return rec?.Schema.Properties.FirstOrDefault(p => string.Equals(p.Id, propId, StringComparison.Ordinal));
    }

    private static bool IsTextEditableProperty(GridPropertyType type) => type switch
    {
        GridPropertyType.Text or GridPropertyType.Number or GridPropertyType.Date or
        GridPropertyType.Url or GridPropertyType.Email or GridPropertyType.Phone or
        GridPropertyType.MultiSelect or GridPropertyType.Title => true,
        _ => false
    };

    private string NormalizeGridCellValue(GridPropertyDefinition prop, string raw, out bool ok)
    {
        ok = true;
        var text = raw.Trim();
        switch (prop.Type)
        {
            case GridPropertyType.Number:
                if (text.Length == 0) return string.Empty;
                if (!double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out _) &&
                    !double.TryParse(text, NumberStyles.Float, CultureInfo.CurrentCulture, out _))
                {
                    ok = false;
                    return raw;
                }
                return text;
            case GridPropertyType.Date:
            case GridPropertyType.CreatedTime:
            case GridPropertyType.LastEditedTime:
                if (text.Length == 0) return string.Empty;
                if (!DateTime.TryParse(text, CultureInfo.CurrentCulture, DateTimeStyles.None, out var dt) &&
                    !DateTime.TryParse(text, CultureInfo.InvariantCulture, DateTimeStyles.None, out dt))
                {
                    ok = false;
                    return raw;
                }
                return dt.ToString(text.Contains(':') ? "yyyy-MM-ddTHH:mm" : "yyyy-MM-dd", CultureInfo.InvariantCulture);
            case GridPropertyType.MultiSelect:
            {
                if (text.Length == 0) return string.Empty;
                var parts = text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
                var ids = new List<string>();
                foreach (var part in parts)
                {
                    var opt = prop.Options?.FirstOrDefault(o =>
                        string.Equals(o.Id, part, StringComparison.OrdinalIgnoreCase) ||
                        string.Equals(o.Name, part, StringComparison.OrdinalIgnoreCase));
                    ids.Add(opt?.Id ?? part);
                }
                return GridService.SerializeStringArray(ids);
            }
            default:
                return text;
        }
    }

    private static string GridCellDisplayValue(GridPropertyDefinition prop, string val)
    {
        if (prop.Type != GridPropertyType.MultiSelect) return val;
        var ids = GridService.ParseStringArray(val);
        if (prop.Options is { Count: > 0 })
        {
            return string.Join(", ", ids.Select(id =>
                prop.Options.FirstOrDefault(o => string.Equals(o.Id, id, StringComparison.OrdinalIgnoreCase))?.Name ?? id));
        }
        return string.Join(", ", ids);
    }

    private string GridCellEditSeed(GridPropertyDefinition prop, string val)
        => prop.Type == GridPropertyType.MultiSelect ? GridCellDisplayValue(prop, val) : val;

    private void BeginGridCellEdit(GridQueryResult query, GridRowView row, GridPropertyDefinition prop, string rawValue, int rowIndex, int colIndex)
    {
        CloseGridPopovers();
        _gridCellDocPath = row.DocPath;
        _gridCellPropId = prop.Id;
        _gridCellText = rawValue;
        _gridCellCaret = rawValue.Length;
        _gridCellRowIndex = rowIndex;
        _gridCellColIndex = colIndex;
        _gridCellGridId = query.Schema.Id;
        _gridCellViewId = query.ActiveView.Id;
    }

    private void CancelGridCellEdit()
    {
        _gridCellDocPath = null;
        _gridCellPropId = null;
        _gridCellText = string.Empty;
        _gridCellCaret = 0;
        _gridCellRowIndex = -1;
        _gridCellColIndex = -1;
    }

    private bool CommitGridCellEdit(int deltaRow = 0, int deltaCol = 0)
    {
        if (_gridCellDocPath is null || _gridCellPropId is null) return false;
        var prop = ResolveGridProperty(_gridCellGridId, _gridCellPropId);
        if (prop is null) { CancelGridCellEdit(); return false; }

        var value = NormalizeGridCellValue(prop, _gridCellText, out var ok);
        if (!ok) return false; // keep editing on invalid input

        if (prop.Type == GridPropertyType.Title)
        {
            Program.ViewModel.RenameGridRow(_gridCellDocPath, value);
        }
        else
        {
            Program.ViewModel.ApplyGridRowUpdate(_gridCellDocPath, new Dictionary<string, string?>
            {
                [_gridCellPropId] = value.Length == 0 ? null : value
            });
        }

        var docPath = _gridCellDocPath;
        var gridId = _gridCellGridId;
        var viewId = _gridCellViewId;
        int rowIndex = _gridCellRowIndex;
        int colIndex = _gridCellColIndex;
        CancelGridCellEdit();
        InvalidateGridCache();

        if (deltaRow != 0 || deltaCol != 0)
            MoveGridCellEdit(docPath, gridId, viewId, rowIndex, colIndex, deltaRow, deltaCol);
        return true;
    }

    private void MoveGridCellEdit(string docPath, string gridId, string viewId, int rowIndex, int colIndex, int deltaRow, int deltaCol)
    {
        var query = GetCachedGridQuery(gridId, viewId);
        if (query is null || query.Rows.Count == 0) return;
        var props = query.Schema.Properties;
        int r = Math.Clamp(rowIndex, 0, query.Rows.Count - 1);
        int c = colIndex;

        for (int step = 0; step < props.Count * Math.Max(1, query.Rows.Count); step++)
        {
            if (deltaCol != 0) c += deltaCol;
            if (deltaRow != 0) r += deltaRow;
            if (c < 0) { c = props.Count - 1; r -= 1; }
            if (c >= props.Count) { c = 0; r += 1; }
            if (r < 0 || r >= query.Rows.Count) return;

            var p = props[c];
            if (!IsTextEditableProperty(p.Type)) continue;
            var row = query.Rows[r];
            row.Values.TryGetValue(p.Id, out var raw);
            BeginGridCellEdit(query, row, p, raw ?? string.Empty, r, c);
            return;
        }
    }

    private static int TextIndexFromX(string text, float localX, float charWidth = 6.4f)
    {
        if (string.IsNullOrEmpty(text)) return 0;
        int idx = (int)MathF.Round(localX / charWidth);
        return Math.Clamp(idx, 0, text.Length);
    }

    private void RunGridAiAutofillAsync(string gridId, string propId, string? onlyDocPath)
        => _ = RunGridAiAutofillCoreAsync(gridId, propId, onlyDocPath);

    private Task RunGridAiAutofillCoreAsync(string gridId, string propId, string? onlyDocPath)
    {
        var rec = Program.ViewModel.Grids.GetGrid(gridId);
        var prop = rec?.Schema.FindProperty(propId);
        if (rec is null || prop is null || string.IsNullOrWhiteSpace(prop.AiAutofillPrompt))
        {
            _gridAiStatus = "Set an AI autofill prompt in the property editor first.";
            return Task.CompletedTask;
        }
        if (_gridAiBusyPropId.Length > 0) return Task.CompletedTask;

        var query = Program.ViewModel.Grids.QueryGrid(gridId);
        if (query is null) return Task.CompletedTask;
        var rows = onlyDocPath is null
            ? query.Rows
            : query.Rows.Where(r => string.Equals(r.DocPath, onlyDocPath, StringComparison.OrdinalIgnoreCase)).ToList();
        if (onlyDocPath is null && rows.Count > 100)
        {
            _gridAiStatus = "AI autofill is limited to 100 rows per run.";
            return Task.CompletedTask;
        }
        rows = rows.ToList();
        if (rows.Count == 0) return Task.CompletedTask;

        _gridAiBusyPropId = propId;
        _gridAiStatus = "AI autofill running…";
        _ = GridAiAutofill.GenerateAsync(Program.ViewModel.Harness, rec.Schema, prop, rows)
            .ContinueWith(task =>
            {
                Program.PostToUi(() =>
                {
                    if (task.IsFaulted)
                    {
                        _gridAiStatus = "AI autofill failed: " + (task.Exception?.GetBaseException().Message ?? "Unknown error");
                    }
                    else
                    {
                        var updates = task.Result;
                        foreach (var (path, value) in updates)
                            Program.ViewModel.ApplyGridRowUpdate(path, new Dictionary<string, string?> { [propId] = value });
                        _gridAiStatus = updates.Count == 0 ? "No empty cells to fill." : $"Filled {updates.Count} cell(s).";
                        InvalidateGridCache();
                    }

                    _gridAiBusyPropId = string.Empty;
                    Program.ViewModel.NotifyGridChanged();
                });
            }, TaskScheduler.Default);
        return Task.CompletedTask;
    }


    // Per-block internal scroll state (grids scroll inside their card, not the page).
    private readonly Dictionary<string, GpuRect> _gridBodyRects = new(StringComparer.Ordinal);
    private readonly Dictionary<string, (float X, float Y)> _gridScroll = new(StringComparer.Ordinal);
    private readonly Dictionary<string, float> _gridMaxScrollY = new(StringComparer.Ordinal);
    private readonly Dictionary<string, float> _gridMaxScrollX = new(StringComparer.Ordinal);
    private readonly Dictionary<string, float> _gridMaxScrollYLast = new(StringComparer.Ordinal);
    private readonly List<(GpuRect Rect, bool Cell, string RowId, string GridId, string DocPath)> _gridSelectionTargets = new();
    private const float MaxTableBodyHeight = 420f;

    /// <summary>Returns true when the wheel was consumed by a grid under the cursor.</summary>
    private bool TryHandleGridWheel(int delta)
    {
        if (_gridBodyRects.Count == 0) return false;
        foreach (var (blockId, rect) in _gridBodyRects)
        {
            if (!rect.Contains(_hoverX, _hoverY)) continue;

            var state = _gridScroll.TryGetValue(blockId, out var current) ? current : default;
            float maxY = _gridMaxScrollYLast.GetValueOrDefault(blockId);
            float maxX = _gridMaxScrollX.GetValueOrDefault(blockId);
            bool shift = Win32.IsKeyDown(Win32.VK_SHIFT);
            if (shift && maxX <= 0f && maxY > 0f)
                state.Y = Math.Clamp(state.Y - Math.Sign(delta) * 48f, 0f, maxY);
            else if (maxX > 0f || maxY > 0f)
            {
                if (shift)
                    state.X = Math.Clamp(state.X - Math.Sign(delta) * 56f, 0f, maxX);
                else
                    state.Y = Math.Clamp(state.Y - Math.Sign(delta) * 48f, 0f, maxY);
            }
            _gridScroll[blockId] = state;
            return maxX > 0f || maxY > 0f;
        }
        return false;
    }

    private bool TryHandleGridSelectionClick(float x, float y)
    {
        bool controlDown = Win32.IsKeyDown(Win32.VK_CONTROL);
        if (controlDown)
        {
            foreach (var (rect, _, rowId, gridId, _) in _gridSelectionTargets.Where(t => !t.Cell))
            {
                if (!rect.Contains(x, y)) continue;
                var selected = _gridSelectedRows.TryGetValue(gridId, out var ids)
                    ? ids
                    : (_gridSelectedRows[gridId] = new HashSet<string>(StringComparer.Ordinal));
                if (!selected.Add(rowId)) selected.Remove(rowId);
                return true;
            }
        }

        // Title editing takes precedence over row selection when both hit boxes overlap.
        foreach (var (rect, cell, rowId, gridId, docPath) in _gridSelectionTargets.Where(t => t.Cell))
        {
            if (!rect.Contains(x, y)) continue;
            var query = Program.ViewModel.Grids.QueryGrid(gridId);
            if (query is null) return false;
            var index = query.Rows.FindIndex(r => string.Equals(r.DocPath, docPath, StringComparison.OrdinalIgnoreCase));
            if (index < 0) return false;
            var row = query.Rows[index];
            BeginGridCellEdit(query, row, new GridPropertyDefinition("title", "Title", GridPropertyType.Title), row.Title, index, 0);
            return true;
        }

        // Multi-row selection is additive with Ctrl; plain clicks preserve existing open-row behavior.
        return false;
    }

    /// <summary>Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y while the pointer is over a grid body.</summary>
    private bool TryHandleGridUndoRedo(int vk, bool ctrl, bool shift)
    {
        if (!ctrl) return false;

        bool overGrid = false;
        if (_gridCellDocPath is not null)
            overGrid = true;
        foreach (var rect in _gridBodyRects.Values)
        {
            if (rect.Contains(_hoverX, _hoverY)) { overGrid = true; break; }
        }
        if (!overGrid) return false;

        if (_gridCellDocPath is not null)
        {
            if (!CommitGridCellEdit()) return true;
        }

        if (vk == Win32.VK_Z)
        {
            bool handled = shift ? Program.ViewModel.RedoGrid() : Program.ViewModel.UndoGrid();
            if (handled) InvalidateGridCache();
            return handled;
        }
        if (vk == Win32.VK_Y)
        {
            bool handled = Program.ViewModel.RedoGrid();
            if (handled) InvalidateGridCache();
            return handled;
        }
        return false;
    }

    // Grid table column-border resize slider state
    private readonly List<(GpuRect Rect, string GridId, string ViewId, string PropId, float CurrentW, float MinW)> _gridResizeHandles = new();
    private string? _gridResizingGridId;
    private string? _gridResizingViewId;
    private string? _gridResizingPropId;
    private float _gridResizingStartX;
    private float _gridResizingStartW;
    private float _gridResizingMinW = 90f;
    private float _gridResizingLiveW;

    private bool TryStartGridColumnResize(float x, float y)
    {
        foreach (var (rect, gridId, viewId, propId, currentW, minW) in _gridResizeHandles)
        {
            if (rect.Contains(x, y))
            {
                _gridResizingGridId = gridId;
                _gridResizingViewId = viewId;
                _gridResizingPropId = propId;
                _gridResizingStartX = x;
                _gridResizingStartW = currentW;
                _gridResizingMinW = minW;
                _gridResizingLiveW = currentW;
                return true;
            }
        }
        return false;
    }

    private bool HandleGridColumnResizeMove(float x)
    {
        if (_gridResizingGridId is null || _gridResizingPropId is null) return false;
        _gridResizingLiveW = Math.Clamp(_gridResizingStartW + (x - _gridResizingStartX), _gridResizingMinW, 600f);
        return true;
    }

    private void CommitGridColumnResize()
    {
        if (_gridResizingGridId is not null && _gridResizingViewId is not null && _gridResizingPropId is not null)
        {
            Program.ViewModel.Grids.SetViewColumnWidth(_gridResizingGridId, _gridResizingViewId, _gridResizingPropId, _gridResizingLiveW);
            InvalidateGridCache();
            Program.ViewModel.NotifyGridChanged();
        }
        _gridResizingGridId = null;
        _gridResizingViewId = null;
        _gridResizingPropId = null;
    }

    private void CloseGridPopovers()
    {
        _gridAddPropOpen = false;
        _gridPropEditorOpen = false;
        _gridPopoverGridId = string.Empty;
        _gridPopoverPropId = string.Empty;
        _gridPropNameInput = string.Empty;
        _gridPropFormulaInput = string.Empty;
        _gridPropAiInput = string.Empty;
        _gridPropField = 0;
        _editingRowPropId = null;
        _editingRowPropText = string.Empty;
        _gridRenamingId = null;
        _gridRenameInput = string.Empty;
        _gridAddViewOpen = false;
        _gridAddViewBlockId = string.Empty;
        _gridFilterOpen = false;
        _gridSortOpen = false;
        _gridGroupOpen = false;
        _gridTemplateOpen = false;
        _gridFilterActiveRule = -1;
        _gridFilterDraft.Clear();
        _gridSortDraft.Clear();
        _gridTemplateNameInput = string.Empty;
        CancelGridCellEdit();
    }

    private bool HandleGridPopoverChar(char ch)
    {
        if (_gridCellDocPath is not null)
        {
            if (char.IsControl(ch)) return true;
            int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
            _gridCellText = _gridCellText.Insert(caret, ch.ToString());
            _gridCellCaret = caret + 1;
            return true;
        }
        if (_gridFilterOpen && _gridFilterActiveRule >= 0 && _gridFilterActiveRule < _gridFilterDraft.Count)
        {
            if (char.IsControl(ch)) return true;
            var rule = _gridFilterDraft[_gridFilterActiveRule];
            _gridFilterDraft[_gridFilterActiveRule] = rule with { Value = rule.Value + ch };
            return true;
        }
        if (_gridTemplateOpen)
        {
            if (char.IsControl(ch)) return true;
            _gridTemplateNameInput += ch;
            return true;
        }
        if (_gridSearchOpen && !_gridAddPropOpen && !_gridPropEditorOpen && _gridRenamingId is null && _editingRowPropId is null)
        {
            if (char.IsControl(ch)) return true;
            SetActiveGridSearch(ActiveGridSearch + ch);
            InvalidateGridCache();
            return true;
        }
        if (_gridRenamingId is not null)
        {
            if (char.IsControl(ch)) return true;
            _gridRenameInput += ch;
            return true;
        }
        if (_editingRowPropId is not null)
        {
            if (char.IsControl(ch)) return true;
            _editingRowPropText += ch;
            return true;
        }
        if (!_gridAddPropOpen && !_gridPropEditorOpen) return false;
        if (char.IsControl(ch)) return true;
        if (_gridPropEditorOpen)
        {
            if (_gridPropField == 1) _gridPropFormulaInput += ch;
            else if (_gridPropField == 2) _gridPropAiInput += ch;
            else _gridPropNameInput += ch;
        }
        else
        {
            _gridPropNameInput += ch;
        }
        return true;
    }

    private bool HandleGridPopoverKeyDown(int vk, bool ctrl, bool shift)
    {
        if (_gridCellDocPath is not null && _gridCellPropId is not null)
        {
            if (ctrl && vk == Win32.VK_C)
            {
                if (_gridCellText.Length > 0) Win32.SetClipboardText(Program.WindowHandle, _gridCellText);
                return true;
            }
            if (ctrl && vk == Win32.VK_V)
            {
                var clip = Win32.GetClipboardText(Program.WindowHandle);
                if (!string.IsNullOrEmpty(clip))
                {
                    int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
                    _gridCellText = _gridCellText.Insert(caret, clip);
                    _gridCellCaret = caret + clip.Length;
                }
                return true;
            }
            if (ctrl && vk == Win32.VK_X)
            {
                if (_gridCellText.Length > 0) Win32.SetClipboardText(Program.WindowHandle, _gridCellText);
                CancelGridCellEdit();
                return true;
            }
            if (ctrl && vk == Win32.VK_A)
            {
                _gridCellCaret = _gridCellText.Length;
                return true;
            }
            if (vk == Win32.VK_ESCAPE) { CancelGridCellEdit(); return true; }
            if (vk == Win32.VK_BACK && ctrl)
            {
                int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
                int start = caret;
                while (start > 0 && char.IsWhiteSpace(_gridCellText[start - 1])) start--;
                while (start > 0 && !char.IsWhiteSpace(_gridCellText[start - 1])) start--;
                _gridCellText = _gridCellText.Remove(start, caret - start);
                _gridCellCaret = start;
                return true;
            }
            if (vk == Win32.VK_LEFT)
            {
                if (!ctrl)
                    _gridCellCaret = Math.Max(0, Math.Clamp(_gridCellCaret, 0, _gridCellText.Length) - 1);
                else
                {
                    int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
                    while (caret > 0 && char.IsWhiteSpace(_gridCellText[caret - 1])) caret--;
                    while (caret > 0 && !char.IsWhiteSpace(_gridCellText[caret - 1])) caret--;
                    _gridCellCaret = caret;
                }
                return true;
            }
            if (vk == Win32.VK_RIGHT)
            {
                if (!ctrl)
                    _gridCellCaret = Math.Min(_gridCellText.Length, Math.Clamp(_gridCellCaret, 0, _gridCellText.Length) + 1);
                else
                {
                    int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
                    while (caret < _gridCellText.Length && !char.IsWhiteSpace(_gridCellText[caret])) caret++;
                    while (caret < _gridCellText.Length && char.IsWhiteSpace(_gridCellText[caret])) caret++;
                    _gridCellCaret = caret;
                }
                return true;
            }
            if (vk == Win32.VK_HOME) { _gridCellCaret = 0; return true; }
            if (vk == Win32.VK_END) { _gridCellCaret = _gridCellText.Length; return true; }
            if (vk == Win32.VK_BACK)
            {
                int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
                if (caret > 0)
                {
                    _gridCellText = _gridCellText.Remove(caret - 1, 1);
                    _gridCellCaret = caret - 1;
                }
                return true;
            }
            if (vk == Win32.VK_DELETE)
            {
                int caret = Math.Clamp(_gridCellCaret, 0, _gridCellText.Length);
                if (caret < _gridCellText.Length)
                    _gridCellText = _gridCellText.Remove(caret, 1);
                return true;
            }
            if (vk == Win32.VK_RETURN && ctrl)
            {
                CommitGridCellEdit();
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                CommitGridCellEdit();
                return true;
            }
            if (vk == Win32.VK_TAB)
            {
                CommitGridCellEdit(deltaCol: shift ? -1 : 1);
                return true;
            }
            if (vk == Win32.VK_UP) { CommitGridCellEdit(deltaRow: -1); return true; }
            if (vk == Win32.VK_DOWN) { CommitGridCellEdit(deltaRow: 1); return true; }
            return false;
        }
        if (_gridFilterOpen || _gridSortOpen || _gridGroupOpen || _gridTemplateOpen)
        {
            if (vk == Win32.VK_ESCAPE) { CloseGridPopovers(); return true; }
            if (_gridFilterOpen)
            {
                if (vk == Win32.VK_RETURN) { CommitFilterDraft(); _gridFilterActiveRule = -1; return true; }
                if (vk == Win32.VK_BACK && _gridFilterActiveRule >= 0 && _gridFilterActiveRule < _gridFilterDraft.Count)
                {
                    var rule = _gridFilterDraft[_gridFilterActiveRule];
                    if (rule.Value.Length > 0)
                        _gridFilterDraft[_gridFilterActiveRule] = rule with { Value = rule.Value[..^1] };
                    return true;
                }
                if (vk == Win32.VK_DELETE && _gridFilterActiveRule >= 0 && _gridFilterActiveRule < _gridFilterDraft.Count)
                {
                    _gridFilterDraft.RemoveAt(_gridFilterActiveRule);
                    _gridFilterActiveRule = -1;
                    CommitFilterDraft();
                    return true;
                }
            }
            if (_gridTemplateOpen && vk == Win32.VK_BACK && _gridTemplateNameInput.Length > 0)
            {
                _gridTemplateNameInput = _gridTemplateNameInput[..^1];
                return true;
            }
            return true;
        }
        if (_gridSearchOpen && !_gridAddPropOpen && !_gridPropEditorOpen && _gridRenamingId is null && _editingRowPropId is null)
        {
            if (vk == Win32.VK_ESCAPE) { _gridSearchOpen = false; SetActiveGridSearch(string.Empty); InvalidateGridCache(); return true; }
            if (vk == Win32.VK_BACK && ActiveGridSearch.Length > 0) { SetActiveGridSearch(ActiveGridSearch[..^1]); InvalidateGridCache(); return true; }
        }
        if (_gridRenamingId is not null)
        {
            if (vk == Win32.VK_ESCAPE) { _gridRenamingId = null; _gridRenameInput = string.Empty; return true; }
            if (vk == Win32.VK_BACK && _gridRenameInput.Length > 0) { _gridRenameInput = _gridRenameInput[..^1]; return true; }
            if (vk == Win32.VK_RETURN)
            {
                Program.ViewModel.RenameGridAndFolder(_gridRenamingId, _gridRenameInput);
                InvalidateGridCache();
                _gridRenamingId = null;
                _gridRenameInput = string.Empty;
                return true;
            }
            return false;
        }
        if (_editingRowPropId is not null)
        {
            if (vk == Win32.VK_ESCAPE)
            {
                _editingRowPropId = null;
                _editingRowPropText = string.Empty;
                return true;
            }
            if (vk == Win32.VK_BACK && _editingRowPropText.Length > 0)
            {
                _editingRowPropText = _editingRowPropText[..^1];
                return true;
            }
            if (vk == Win32.VK_RETURN)
            {
                CommitRowPropertyInlineEdit();
                return true;
            }
            return false;
        }
        if (!_gridAddPropOpen && !_gridPropEditorOpen) return false;
        if (vk == Win32.VK_ESCAPE)
        {
            CloseGridPopovers();
            return true;
        }
        if (vk == Win32.VK_TAB && _gridPropEditorOpen)
        {
            var editingProp = ResolveGridProperty(_gridPopoverGridId, _gridPopoverPropId);
            var allowedFields = editingProp?.Type == GridPropertyType.Formula
                ? new[] { 0, 1 }
                : editingProp?.Type is GridPropertyType.Text or GridPropertyType.Number
                    ? new[] { 0, 2 }
                    : new[] { 0 };
            int currentField = Array.IndexOf(allowedFields, _gridPropField);
            _gridPropField = allowedFields[(currentField + 1) % allowedFields.Length];
            return true;
        }
        if (vk == Win32.VK_BACK)
        {
            if (_gridPropEditorOpen && _gridPropField == 1)
            {
                if (_gridPropFormulaInput.Length > 0) _gridPropFormulaInput = _gridPropFormulaInput[..^1];
            }
            else if (_gridPropEditorOpen && _gridPropField == 2)
            {
                if (_gridPropAiInput.Length > 0) _gridPropAiInput = _gridPropAiInput[..^1];
            }
            else if (_gridPropNameInput.Length > 0)
            {
                _gridPropNameInput = _gridPropNameInput[..^1];
            }
            return true;
        }
        if (vk == Win32.VK_RETURN)
        {
            if (_gridPropEditorOpen && !string.IsNullOrEmpty(_gridPopoverGridId) && !string.IsNullOrEmpty(_gridPopoverPropId))
            {
                var prop = ResolveGridProperty(_gridPopoverGridId, _gridPopoverPropId);
                Program.ViewModel.Grids.UpdateProperty(_gridPopoverGridId, _gridPopoverPropId, newName: _gridPropNameInput);
                if (prop?.Type == GridPropertyType.Formula)
                    Program.ViewModel.Grids.SetPropertyFormula(_gridPopoverGridId, _gridPopoverPropId, _gridPropFormulaInput);
                if (prop?.Type is GridPropertyType.Text or GridPropertyType.Number)
                    Program.ViewModel.Grids.SetPropertyAiPrompt(_gridPopoverGridId, _gridPopoverPropId, _gridPropAiInput);
                InvalidateGridCache();
                Program.ViewModel.NotifyGridChanged();
            }
            CloseGridPopovers();
            return true;
        }
        return false;
    }

    private void CommitRowPropertyInlineEdit()
    {
        if (_document is null || _editingRowPropId is null) return;
        var propId = _editingRowPropId;
        var val = string.IsNullOrWhiteSpace(_editingRowPropText) ? null : _editingRowPropText.Trim();
        _editingRowPropId = null;
        _editingRowPropText = string.Empty;

        if (_document.DocumentPath is { Length: > 0 } docPath)
            Program.ViewModel.ApplyGridRowUpdate(docPath, new Dictionary<string, string?> { [propId] = val });
        InvalidateGridCache();
        Program.ViewModel.NotifyGridChanged();
    }

    private void ApplyGridSlashAction(BlockViewModel block, string actionId)
    {
        var layout = actionId switch
        {
            "grid:board" => GridViewLayout.Board,
            "grid:gallery" => GridViewLayout.Gallery,
            "grid:list" => GridViewLayout.List,
            "grid:calendar" => GridViewLayout.Calendar,
            _ => GridViewLayout.Table
        };

        if (actionId == "grid:fullpage")
        {
            var folder = AppPaths.UniqueDirectoryPath(AppPaths.DocumentsDirectory(), "New grid");
            var schema = Program.ViewModel.Grids.CreateGrid(folder, "New grid");
            var pagePath = Path.Combine(folder, "Grid.templnote");
            var pageDoc = new Document();
            var h1 = Block.Create(BlockType.Heading, schema.Title);
            h1.HeadingLevel = 1;
            pageDoc.AppendBlock(h1);
            var dbBlock = Block.Create(BlockType.GridView);
            dbBlock.Metadata["gridId"] = schema.Id;
            dbBlock.Metadata["viewId"] = "table";
            pageDoc.AppendBlock(dbBlock);
            File.WriteAllText(pagePath, pageDoc.ToJson().ToJsonString(new System.Text.Json.JsonSerializerOptions { WriteIndented = true }));

            _document?.SetBlockType(block.Id, "pageLink", 0);
            _document?.SetBlockMetadata(block.Id, "pagePath", pagePath);
            _document?.SetBlockMetadata(block.Id, "gridId", schema.Id);
            _document?.SetBlockText(block, schema.Title);
            Program.ViewModel.RefreshExplorer();
            SubpageOpenRequested?.Invoke(pagePath);
            return;
        }

        // Inline database or specific view: create a fresh empty database (Name only) and link block
        var inlineFolder = AppPaths.UniqueDirectoryPath(AppPaths.DocumentsDirectory(), "New grid");
        var inlineSchema = Program.ViewModel.Grids.CreateGrid(inlineFolder, "New grid");
        string viewId = "table";
        if (layout != GridViewLayout.Table)
        {
            viewId = layout.ToString().ToLowerInvariant();
            inlineSchema.Views.Add(new GridViewDefinition(
                viewId, layout.ToString(), layout, [], [],
                layout == GridViewLayout.Board ? "status" : null,
                ["title"]));
            Program.ViewModel.Grids.SaveSchema(inlineFolder, inlineSchema);
        }

        _document?.SetBlockType(block.Id, "gridView", 0);
        _document?.SetBlockMetadata(block.Id, "gridId", inlineSchema.Id);
        _document?.SetBlockMetadata(block.Id, "viewId", viewId);
        InvalidateGridCache();
        Program.ViewModel.RefreshExplorer();
    }

    private GridQueryResult? GetCachedGridQuery(string gridId, string viewId)
    {
        if (string.IsNullOrEmpty(gridId)) return null;
        if (_lastSeenDbVersion != Program.ViewModel.GridVersion)
        {
            _gridQueryCache.Clear();
            _lastSeenDbVersion = Program.ViewModel.GridVersion;
        }
        var search = _gridSearchOpen
            && string.Equals(_gridSearchGridId, gridId, StringComparison.Ordinal)
            && ActiveGridSearch.Length > 0
                ? ActiveGridSearch
                : null;
        var key = $"{gridId}:{viewId}:{search ?? string.Empty}";
        if (_gridQueryCache.TryGetValue(key, out var cached) && (DateTime.UtcNow - cached.At).TotalMilliseconds < 350)
            return cached.Result;

        var res = Program.ViewModel.Grids.QueryGrid(gridId, viewId, search);
        if (_gridQueryCache.Count > 32) _gridQueryCache.Clear();
        _gridQueryCache[key] = (DateTime.UtcNow, res);
        return res;
    }

    private void InvalidateGridCache() => _gridQueryCache.Clear();

    private float RenderGridViewBlock(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        BlockViewModel block,
        float x,
        float y,
        float w,
        ThemePalette theme)
    {
        float cardW = Math.Max(280f, w - 12f);
        if (string.IsNullOrWhiteSpace(block.GridId))
            return RenderUnlinkedGridCard(gpu, cache, icons, block, x, y, cardW, theme);

        var query = GetCachedGridQuery(block.GridId, block.GridViewId);
        if (query is null)
            return RenderUnlinkedGridCard(gpu, cache, icons, block, x, y, cardW, theme);

        var schema = query.Schema;
        var activeView = query.ActiveView;
        bool isEmptyTemplateState = schema.Properties.Count <= 1 && query.Rows.Count == 0;
        string? aiColumnPropId = schema.Properties.FirstOrDefault(p =>
            string.Equals(p.AiAutofillPrompt, "__grid_ai_column__", StringComparison.Ordinal))?.Id;
        float headerH = 40f;
        float presetBarH = isEmptyTemplateState ? 34f : 0f;
        float bodyY = y + headerH;

        float[]? tableRowHeights = null;
        float[]? tableColWidths = null;
        List<GridPropertyDefinition>? tableProps = null;
        float fullContentH = activeView.Layout switch
        {
            GridViewLayout.Board => MeasureBoardHeight(query),
            GridViewLayout.List => Math.Max(68f, (query.Rows.Count + 1) * 34f + 12f),
            GridViewLayout.Gallery => MeasureGalleryHeight(query, cardW),
            GridViewLayout.Calendar => 300f,
            GridViewLayout.Timeline => MeasureTimelineHeight(query),
            GridViewLayout.Chart => 250f,
            _ => MeasureTableGridLayout(cache, query, out tableProps, out tableColWidths, out tableRowHeights)
        };
        float contentH = fullContentH;
        if (activeView.Layout == GridViewLayout.Table)
        {
            float tableBodyContentH = Math.Max(0f, fullContentH - 32f - 34f);
            contentH = 32f + Math.Min(tableBodyContentH, MaxTableBodyHeight) + 34f;
        }
        if (schema.Properties.Any(p => !string.IsNullOrWhiteSpace(p.AiAutofillPrompt)))
            contentH += 18f;
        var outerRect = new GpuRect(x, y, cardW, headerH + contentH + presetBarH);

        // Header bar: on Full-Page DB the H1 at the top is the title, so only show tabs + New button;
        // on Inline / Linked views show FluentUI icon + clickable renameable title + tabs + New button.
        bool isFullPageDb = _document?.IsGridFullPage == true &&
            !string.IsNullOrEmpty(_document.DocumentPath) &&
            string.Equals(Path.GetFullPath(Path.GetDirectoryName(_document.DocumentPath)!), Path.GetFullPath(query.FolderPath), StringComparison.OrdinalIgnoreCase);

        float tabX;
        if (isFullPageDb)
        {
            tabX = x + 8f;
        }
        else
        {
            icons.DrawIcon(GridFluentIcon, x + 12f, y + 12f, 16f, theme.TextSecondary);
            var titleRect = new GpuRect(x + 34f, y + 8f, 156f, 24f);
            if (_gridRenamingId == schema.Id)
            {
                GpuDraw.FillRoundedRect(gpu, titleRect, 4f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, titleRect, 4f, theme.Accent, 1.25f);
                GpuDraw.DrawText(gpu, cache, _gridRenameInput.Length > 0 ? _gridRenameInput : "Grid name…",
                    new GpuRect(titleRect.X + 6f, titleRect.Y + 4f, titleRect.Width - 10f, 16f),
                    _gridRenameInput.Length > 0 ? theme.TextPrimary : theme.TextMuted, 12.5f, bold: true);
            }
            else
            {
                if (titleRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, titleRect, 4f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, schema.Title, new GpuRect(titleRect.X + 4f, titleRect.Y + 3f, titleRect.Width - 8f, 18f),
                    theme.TextPrimary, 13f, bold: true);
                _overlayTargets.Add((titleRect, () =>
                {
                    CloseGridPopovers();
                    _gridRenamingId = schema.Id;
                    _gridRenameInput = schema.Title;
                }));
            }
            tabX = x + 196f;
        }
        foreach (var v in schema.Views)
        {
            float tabW = Math.Clamp(v.Name.Length * 7.5f + 22f, 52f, 110f);
            if (tabX + tabW > x + cardW - 220f) break;
            var tabRect = new GpuRect(tabX, y + 8f, tabW, 24f);
            bool isActive = string.Equals(v.Id, activeView.Id, StringComparison.Ordinal);
            if (isActive)
                GpuDraw.FillRoundedRect(gpu, tabRect, 5f, theme.HoverBackground);
            else if (tabRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, tabRect, 5f, new GpuColor(theme.HoverBackground.R, theme.HoverBackground.G, theme.HoverBackground.B, 0.45f));

            GpuDraw.DrawText(gpu, cache, v.Name, new GpuRect(tabX + 8f, y + 11f, tabW - 12f, 18f),
                isActive ? theme.TextPrimary : theme.TextSecondary, 11.5f, bold: isActive);

            var targetViewId = v.Id;
            _overlayTargets.Add((tabRect, () =>
            {
                _document?.SetBlockMetadata(block.Id, "viewId", targetViewId);
                InvalidateGridCache();
            }));
            tabX += tabW + 4f;
        }

        // "+" Add View button
        var addViewBtn = new GpuRect(tabX, y + 8f, 24f, 24f);
        if (addViewBtn.Contains(_hoverX, _hoverY))
            GpuDraw.FillRoundedRect(gpu, addViewBtn, 5f, theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, "+", new GpuRect(addViewBtn.X + 7f, addViewBtn.Y + 3f, 12f, 18f), theme.TextSecondary, 13f);
        _overlayTargets.Add((addViewBtn, () =>
        {
            CloseGridPopovers();
            _gridAddViewOpen = true;
            _gridAddViewBlockId = block.Id;
            _gridPopoverGridId = schema.Id;
            _gridPopoverAnchor = addViewBtn;
        }));

        // Right-side toolbar: filter, sort, search, optional AI autofill, and New.
        float rightX = x + cardW - 70f;
        if (aiColumnPropId is not null)
        {
            rightX -= 72f;
            var aiRect = new GpuRect(rightX, y + 8f, 66f, 24f);
            if (aiRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, aiRect, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, _gridAiBusyPropId.Length > 0 ? "Filling…" : "AI fill",
                new GpuRect(aiRect.X + 7f, aiRect.Y + 4f, aiRect.Width - 10f, 16f),
                _gridAiBusyPropId.Length > 0 ? theme.TextMuted : theme.Accent, 10.5f, bold: true);
            _overlayTargets.Add((aiRect, () =>
            {
                if (aiColumnPropId is { Length: > 0 })
                    RunGridAiAutofillAsync(schema.Id, aiColumnPropId, null);
            }));
        }
        var newBtnRect = new GpuRect(rightX, y + 7f, 60f, 26f);
        GpuDraw.FillRoundedRect(gpu, newBtnRect, 5f, theme.Accent);
        GpuDraw.DrawText(gpu, cache, "New", new GpuRect(newBtnRect.X + 16f, newBtnRect.Y + 5f, 34f, 16f),
            new GpuColor(1f, 1f, 1f, 1f), 11.5f, bold: true);
        _overlayTargets.Add((newBtnRect, () =>
        {
            var newPath = Program.ViewModel.Grids.CreateRow(schema.Id, $"Items {query.Rows.Count + 1}");
            InvalidateGridCache();
            Program.ViewModel.NotifyGridChanged();
            GridRowOpenRequested?.Invoke(newPath);
        }));

        // Search toggle / inline input (state is per grid, not per surface)
        bool searchOpenForThis = _gridSearchOpen && string.Equals(_gridSearchGridId, schema.Id, StringComparison.Ordinal);
        var searchText = searchOpenForThis ? ActiveGridSearch : string.Empty;
        rightX -= searchOpenForThis ? 124f : 28f;
        var searchRect = new GpuRect(rightX, y + 8f, searchOpenForThis ? 118f : 24f, 24f);
        if (searchOpenForThis)
        {
            GpuDraw.FillRoundedRect(gpu, searchRect, 5f, theme.SurfaceBackground);
            GpuDraw.DrawRoundedRect(gpu, searchRect, 5f, theme.Accent, 1f);
            icons.DrawIcon("ic_fluent_search_16_regular.svg", searchRect.X + 6f, searchRect.Y + 5f, 13f, theme.TextSecondary);
            GpuDraw.DrawText(gpu, cache, searchText.Length > 0 ? searchText : "Search…",
                new GpuRect(searchRect.X + 22f, searchRect.Y + 4f, searchRect.Width - 26f, 16f),
                searchText.Length > 0 ? theme.TextPrimary : theme.TextMuted, 11f);
        }
        else
        {
            if (searchRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, searchRect, 5f, theme.HoverBackground);
            icons.DrawIcon("ic_fluent_search_16_regular.svg", searchRect.X + 5f, searchRect.Y + 5f, 14f, theme.TextSecondary);
        }
        _overlayTargets.Add((searchRect, () =>
        {
            if (searchOpenForThis && searchText.Length == 0)
            {
                _gridSearchOpen = false;
            }
            else
            {
                _gridSearchGridId = schema.Id;
                _gridSearchOpen = true;
                if (!_gridSearchQueries.ContainsKey(schema.Id))
                    _gridSearchQueries[schema.Id] = string.Empty;
            }
        }));

        // Sort pill (opens the sort popover)
        rightX -= 64f;
        var sortCount = activeView.Sorts.Count;
        var sortLabel = sortCount == 0 ? "Sort" : $"Sort ({sortCount})";
        var sortRect = new GpuRect(rightX, y + 8f, 60f, 24f);
        if (sortCount > 0 || sortRect.Contains(_hoverX, _hoverY))
            GpuDraw.FillRoundedRect(gpu, sortRect, 5f, sortCount > 0 ? new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f) : theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, sortLabel, new GpuRect(sortRect.X + 8f, sortRect.Y + 4f, 48f, 16f),
            sortCount > 0 ? theme.Accent : theme.TextSecondary, 11f);
        _overlayTargets.Add((sortRect, () =>
        {
            CloseGridPopovers();
            _gridSortOpen = true;
            _gridPopoverGridId = schema.Id;
            _gridActiveViewId = activeView.Id;
            _gridSortDraft = activeView.Sorts.Select(s => s with { }).ToList();
            _gridPopoverAnchor = sortRect;
        }));

        // Filter pill (opens the filter builder popover)
        {
            rightX -= 66f;
            var filterCount = activeView.Filters.Count;
            var filterLabel = filterCount == 0 ? "Filter" : $"Filter ({filterCount})";
            var filterRect = new GpuRect(rightX, y + 8f, 62f, 24f);
            if (filterCount > 0 || filterRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, filterRect, 5f, filterCount > 0 ? new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f) : theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, filterLabel, new GpuRect(filterRect.X + 6f, filterRect.Y + 4f, 52f, 16f),
                filterCount > 0 ? theme.Accent : theme.TextSecondary, 11f);
            _overlayTargets.Add((filterRect, () =>
            {
                CloseGridPopovers();
                _gridFilterOpen = true;
                _gridPopoverGridId = schema.Id;
                _gridActiveViewId = activeView.Id;
                _gridFilterDraft = activeView.Filters.Select(f => f with { }).ToList();
                _gridFilterConjunction = activeView.FilterConjunction;
                _gridFilterActiveRule = -1;
                _gridPopoverAnchor = filterRect;
            }));
        }

        // Group pill (opens the group-by popover)
        {
            rightX -= 92f;
            var groupProp = activeView.GroupByPropertyId is not null ? schema.FindProperty(activeView.GroupByPropertyId) : null;
            var groupLabel = groupProp is null ? "Group" : $"Group: {groupProp.Name}";
            var groupRect = new GpuRect(rightX, y + 8f, 88f, 24f);
            if (groupProp is not null || groupRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, groupRect, 5f, groupProp is not null ? new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f) : theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, groupLabel, new GpuRect(groupRect.X + 6f, groupRect.Y + 4f, 78f, 16f),
                groupProp is not null ? theme.Accent : theme.TextSecondary, 11f);
            _overlayTargets.Add((groupRect, () =>
            {
                CloseGridPopovers();
                _gridGroupOpen = true;
                _gridPopoverGridId = schema.Id;
                _gridActiveViewId = activeView.Id;
                _gridPopoverAnchor = groupRect;
            }));
        }

        // Template button (new row from template / save a row as template)
        {
            rightX -= 72f;
            var templateRect = new GpuRect(rightX, y + 8f, 68f, 24f);
            if (templateRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, templateRect, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "Template", new GpuRect(templateRect.X + 7f, templateRect.Y + 4f, 56f, 16f),
                theme.TextSecondary, 11f);
            _overlayTargets.Add((templateRect, () =>
            {
                CloseGridPopovers();
                _gridTemplateOpen = true;
                _gridPopoverGridId = schema.Id;
                _gridActiveViewId = activeView.Id;
                _gridTemplateRows = query.Rows;
                _gridTemplateNameInput = string.Empty;
                _gridPopoverAnchor = templateRect;
            }));
        }

        // CSV export button
        {
            rightX -= 56f;
            var csvRect = new GpuRect(rightX, y + 8f, 52f, 24f);
            if (csvRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, csvRect, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, "CSV", new GpuRect(csvRect.X + 10f, csvRect.Y + 4f, 36f, 16f),
                theme.TextSecondary, 11f, bold: true);
            _overlayTargets.Add((csvRect, () => Program.ViewModel.ExportGridCsv(schema.Id)));
        }

        GpuDraw.DrawLine(gpu, x, bodyY, x + cardW, bodyY, theme.Border, 1f);

        if (activeView.Layout == GridViewLayout.Table)
        {
            float tableBodyH = Math.Max(0f, contentH - 32f - 34f);
            _gridBodyRects[block.Id] = new GpuRect(x, bodyY + 32f, cardW, tableBodyH);
        }
        if (aiColumnPropId is not null)
        {
            var aiProperty = schema.FindProperty(aiColumnPropId);
            var aiStatusText = _gridAiStatus;
            var aiStatusRect = new GpuRect(x + 8f, bodyY + contentH - 18f, Math.Max(100f, cardW - 16f), 16f);
            if (string.IsNullOrWhiteSpace(aiStatusText))
                aiStatusText = aiProperty?.AiAutofillPrompt == "__grid_ai_column__"
                    ? "Click AI fill to populate empty cells."
                    : "Manual AI autofill is configured for this column.";
            GpuDraw.DrawText(gpu, cache, aiStatusText, aiStatusRect, theme.TextMuted, 9.5f);
        }

        switch (activeView.Layout)
        {
            case GridViewLayout.Board:
                RenderBoardGridView(gpu, cache, icons, query, x, bodyY, cardW, contentH, theme);
                break;
            case GridViewLayout.List:
                RenderListGridView(gpu, cache, icons, query, x, bodyY, cardW, theme);
                break;
            case GridViewLayout.Gallery:
                RenderGalleryGridView(gpu, cache, query, x, bodyY, cardW, theme);
                break;
            case GridViewLayout.Calendar:
                RenderCalendarGridView(gpu, cache, icons, query, x, bodyY, cardW, theme);
                break;
            case GridViewLayout.Timeline:
                RenderTimelineGridView(gpu, cache, icons, query, x, bodyY, cardW, contentH, theme);
                break;
            case GridViewLayout.Chart:
                RenderChartGridView(gpu, cache, query, x, bodyY, cardW, contentH, theme);
                break;
            default:
                RenderTableGridView(gpu, cache, icons, query, tableProps!, tableColWidths!, tableRowHeights!, x, bodyY, cardW, contentH, block.Id, theme);
                break;
        }

        // Optional Preset Strip when database is still empty (Name-only, 0 rows)
        if (isEmptyTemplateState)
        {
            float py = bodyY + contentH;
            GpuDraw.DrawLine(gpu, x, py, x + cardW, py, theme.Border, 1f);
            GpuDraw.DrawText(gpu, cache, "Presets:", new GpuRect(x + 12f, py + 8f, 54f, 18f), theme.TextMuted, 11f);
            float px = x + 68f;
            foreach (var preset in GridPresets.All)
            {
                float pw = preset.Label.Length * 6.8f + 18f;
                if (px + pw > x + cardW - 10f) break;
                var pRect = new GpuRect(px, py + 5f, pw, 24f);
                GpuDraw.FillRoundedRect(gpu, pRect, 5f, pRect.Contains(_hoverX, _hoverY) ? theme.HoverBackground : theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, pRect, 5f, theme.Border, 1f);
                GpuDraw.DrawText(gpu, cache, preset.Label, new GpuRect(pRect.X + 8f, pRect.Y + 4f, pw - 12f, 16f),
                    theme.TextSecondary, 11f);
                var capturedPreset = preset.Id;
                _overlayTargets.Add((pRect, () =>
                {
                    Program.ViewModel.Grids.ApplyPreset(schema.Id, capturedPreset);
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                }));
                px += pw + 6f;
            }
        }

        return outerRect.Height + 10f;
    }

    private float RenderUnlinkedGridCard(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        BlockViewModel block,
        float x,
        float y,
        float cardW,
        ThemePalette theme)
    {
        var existing = Program.ViewModel.Grids.ListGrids();
        float h = 68f + Math.Min(3, existing.Count) * 28f;
        var rect = new GpuRect(x, y, cardW, h);
        GpuDraw.DrawRoundedRect(gpu, rect, 8f, theme.Border, 1f);

        icons.DrawIcon(GridFluentIcon, x + 14f, y + 13f, 16f, theme.Accent);
        GpuDraw.DrawText(gpu, cache, "New grid", new GpuRect(x + 36f, y + 12f, 180f, 20f),
            theme.TextPrimary, 13f, bold: true);

        var createBtn = new GpuRect(x + cardW - 154f, y + 10f, 140f, 28f);
        GpuDraw.FillRoundedRect(gpu, createBtn, 6f, theme.Accent);
        GpuDraw.DrawText(gpu, cache, "+ Empty Grid", new GpuRect(createBtn.X + 12f, createBtn.Y + 6f, 120f, 16f),
            new GpuColor(1f, 1f, 1f, 1f), 11.5f, bold: true);
        _overlayTargets.Add((createBtn, () =>
        {
            var folder = AppPaths.UniqueDirectoryPath(AppPaths.DocumentsDirectory(), "New grid");
            var schema = Program.ViewModel.Grids.CreateGrid(folder, "New grid");
            _document?.SetBlockMetadata(block.Id, "gridId", schema.Id);
            _document?.SetBlockMetadata(block.Id, "viewId", "table");
            InvalidateGridCache();
            Program.ViewModel.RefreshExplorer();
        }));

        float rowY = y + 46f;
        if (existing.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "Create an empty grid or link an existing one.",
                new GpuRect(x + 14f, rowY, cardW - 28f, 18f), theme.TextMuted, 11.5f);
        }
        else
        {
            foreach (var db in existing.Take(3))
            {
                var linkRect = new GpuRect(x + 14f, rowY, cardW - 28f, 24f);
                if (linkRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, linkRect, 4f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, $"Link: {db.Schema.Title}", new GpuRect(linkRect.X + 6f, linkRect.Y + 4f, linkRect.Width - 12f, 16f),
                    theme.TextSecondary, 11.5f);
                var targetId = db.Schema.Id;
                _overlayTargets.Add((linkRect, () =>
                {
                    _document?.SetBlockMetadata(block.Id, "gridId", targetId);
                    _document?.SetBlockMetadata(block.Id, "viewId", "table");
                    InvalidateGridCache();
                }));
                rowY += 28f;
            }
        }

        return h + 10f;
    }

    private float MeasureTableGridLayout(
        TextLayoutCache cache,
        GridQueryResult query,
        out List<GridPropertyDefinition> props,
        out float[] colWidths,
        out float[] rowHeights)
    {
        props = ResolveVisibleProperties(query.Schema, query.ActiveView);
        colWidths = new float[props.Count];
        for (int i = 0; i < props.Count; i++)
        {
            var p = props[i];
            float minW = GridService.MinColumnWidth(p.Type);
            float cw;
            if (_gridResizingGridId == query.Schema.Id && _gridResizingPropId == p.Id)
                cw = _gridResizingLiveW;
            else if (query.ActiveView.ColumnWidths is not null && query.ActiveView.ColumnWidths.TryGetValue(p.Id, out var savedW))
                cw = Math.Clamp(savedW, minW, 600f);
            else
                cw = p.Type == GridPropertyType.Title ? 170f : (p.Type == GridPropertyType.Checkbox ? 86f : 125f);
            colWidths[i] = Math.Max(minW, cw);
        }

        // Fixed 34px rows keep measurement O(rows) and make virtualization cheap.
        // Cell text is ellipsized, which matches how dense tables read best.
        rowHeights = new float[query.Rows.Count];
        Array.Fill(rowHeights, 34f);

        // 32px header + rows + 34px "+ New page" footer
        return Math.Max(104f, 32f + query.Rows.Count * 34f + 34f);
    }

    private void RenderTableGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        GridQueryResult query,
        List<GridPropertyDefinition> props,
        float[] colWidths,
        float[] rowHeights,
        float x,
        float y,
        float w,
        float viewportH,
        string blockId,
        ThemePalette theme)
    {
        const float headerH = 32f;
        const float footerH = 34f;
        float bodyTop = y + headerH;
        float bodyH = Math.Max(0f, viewportH - headerH - footerH);
        float rowsTotalH = 0f;
        foreach (var h in rowHeights) rowsTotalH += h;
        float colsTotalW = 0f;
        foreach (var cw in colWidths) colsTotalW += cw;

        var scroll = _gridScroll.TryGetValue(blockId, out var s) ? s : default;
        float maxScrollY = Math.Max(0f, rowsTotalH - bodyH);
        float maxScrollX = Math.Max(0f, colsTotalW - w);
        scroll.Y = Math.Clamp(scroll.Y, 0f, maxScrollY);
        scroll.X = Math.Clamp(scroll.X, 0f, maxScrollX);
        _gridScroll[blockId] = scroll;
        _gridMaxScrollY[blockId] = maxScrollY;
        _gridMaxScrollYLast[blockId] = maxScrollY;
        _gridMaxScrollX[blockId] = maxScrollX;

        // Column headers stay fixed while rows scroll.
        GpuDraw.PushClip(gpu, new GpuRect(x, y, w, headerH));
        try
        {
            float curX = x - scroll.X;
            for (int c = 0; c < props.Count; c++)
            {
                var p = props[c];
                float thisW = colWidths[c];
                if (curX + thisW <= x) { curX += thisW; continue; }
                if (curX >= x + w) break;
                float visL = Math.Max(curX, x);
                float visR = Math.Min(curX + thisW, x + w);
                float visibleW = visR - visL;
                if (visibleW <= 0.5f) { curX += thisW; continue; }

                var colHdrRect = new GpuRect(visL, y, visibleW, headerH);
                if (colHdrRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRect(gpu, colHdrRect, theme.HoverBackground);

                icons.DrawIcon(PropertyTypeIcon(p.Type), curX + 8f, y + 9f, 14f, theme.TextSecondary);
                if (visibleW > 36f)
                    GpuDraw.DrawText(gpu, cache, p.Name, new GpuRect(curX + 26f, y + 8f, Math.Max(8f, thisW - 32f), 18f),
                        theme.TextSecondary, 11.5f, bold: true);
                if (c > 0) GpuDraw.DrawLine(gpu, visL, y, visL, y + headerH, theme.Border, 1f);

                var capturedGridId = query.Schema.Id;
                var capturedProp = p;
                var anchor = colHdrRect;
                _overlayTargets.Add((new GpuRect(colHdrRect.X, colHdrRect.Y, Math.Max(8f, colHdrRect.Width - 5f), colHdrRect.Height), () =>
                {
                    _gridAddPropOpen = false;
                    _gridPropEditorOpen = true;
                    _gridPopoverGridId = capturedGridId;
                    _gridPopoverPropId = capturedProp.Id;
                    _gridPropNameInput = capturedProp.Name;
                    _gridPropFormulaInput = capturedProp.Formula ?? string.Empty;
                    _gridPropAiInput = capturedProp.AiAutofillPrompt ?? string.Empty;
                    _gridPropField = 0;
                    _gridPopoverAnchor = anchor;
                }));

                float divX = curX + thisW;
                if (divX >= x && divX <= x + w)
                {
                    var divRect = new GpuRect(divX - 4f, y, 8f, viewportH);
                    bool divActive = divRect.Contains(_hoverX, _hoverY) ||
                        (_gridResizingGridId == query.Schema.Id && _gridResizingPropId == p.Id);
                    if (divActive)
                        GpuDraw.FillRect(gpu, new GpuRect(divX - 1f, y, 2f, viewportH), theme.Accent);
                    _gridResizeHandles.Add((divRect, query.Schema.Id, query.ActiveView.Id, p.Id, thisW, GridService.MinColumnWidth(p.Type)));
                }
                curX += thisW;
            }

            // "+ Add property" sits after the last column in scrolled space.
            float addX = x + colsTotalW - scroll.X;
            if (addX < x + w)
            {
                float addPropW = x + w - addX;
                var addPropRect = new GpuRect(addX, y, addPropW, headerH);
                GpuDraw.DrawLine(gpu, addX, y, addX, y + headerH, theme.Border, 1f);
                if (addPropRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRect(gpu, addPropRect, theme.HoverBackground);
                GpuDraw.PushClip(gpu, addPropRect);
                try
                {
                    GpuDraw.DrawText(gpu, cache, "+ Add property", new GpuRect(addPropRect.X + 10f, addPropRect.Y + 8f, Math.Max(12f, addPropRect.Width - 14f), 18f),
                        theme.TextMuted, 11.5f);
                }
                finally { GpuDraw.PopClip(gpu); }
                var addGridId = query.Schema.Id;
                var addAnchor = addPropRect;
                _overlayTargets.Add((addPropRect, () =>
                {
                    _gridPropEditorOpen = false;
                    _gridAddPropOpen = true;
                    _gridPopoverGridId = addGridId;
                    _gridPopoverPropId = string.Empty;
                    _gridPropNameInput = string.Empty;
                    _gridPropFormulaInput = string.Empty;
                    _gridPropAiInput = string.Empty;
                    _gridPropField = 0;
                    _gridPopoverAnchor = addAnchor;
                }));
            }
        }
        finally { GpuDraw.PopClip(gpu); }

        // Rows: only rows intersecting the viewport are drawn (virtualized).
        GpuDraw.PushClip(gpu, new GpuRect(x, bodyTop, w, bodyH));
        try
        {
            float accH = 0f;
            for (int r = 0; r < query.Rows.Count; r++)
            {
                var row = query.Rows[r];
                float rowH = rowHeights[r];
                float rowTop = accH;
                accH += rowH;
                if (accH <= scroll.Y) continue;
                if (rowTop >= scroll.Y + bodyH) break;

                float rowY = bodyTop + rowTop - scroll.Y;
                GpuDraw.DrawLine(gpu, x, rowY, x + w, rowY, theme.Border, 1f);

                float curX = x - scroll.X;
                for (int c = 0; c < props.Count; c++)
                {
                    var p = props[c];
                    float thisW = colWidths[c];
                    if (curX + thisW <= x) { curX += thisW; continue; }
                    if (curX >= x + w) break;
                    float visL = Math.Max(curX, x);
                    float visR = Math.Min(curX + thisW, x + w);
                    float visW = visR - visL;
                    if (visW <= 0.5f) { curX += thisW; continue; }

                    var cellRect = new GpuRect(visL, rowY, visW, rowH);
                    if (c > 0) GpuDraw.DrawLine(gpu, visL, rowY, visL, rowY + rowH, theme.Border, 1f);
                    row.Values.TryGetValue(p.Id, out var val);
                    val ??= string.Empty;

                    if (p.Type == GridPropertyType.Title)
                    {
                        bool hovered = cellRect.Contains(_hoverX, _hoverY);
                        _gridSelectionTargets.Add((cellRect, false, row.RowId, query.Schema.Id, row.DocPath));
                        if (row.RowId.Length > 0 && _gridSelectedRows.TryGetValue(query.Schema.Id, out var selectedRows) && selectedRows.Contains(row.RowId))
                            GpuDraw.FillRect(gpu, cellRect, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.16f));
                        if (hovered)
                            GpuDraw.FillRect(gpu, cellRect, theme.HoverBackground);
                        bool showActions = hovered && visW > 110f;
                        float actionsW = showActions ? 80f : 0f;
                        var textRect = new GpuRect(curX + 26f, rowY + 8f, Math.Max(12f, thisW - 34f - actionsW), Math.Max(16f, rowH - 14f));
                        GpuDraw.PushClip(gpu, new GpuRect(curX + 2f, rowY + 1f, Math.Max(8f, thisW - 4f), rowH - 2f));
                        try
                        {
                            icons.DrawIcon("ic_fluent_document_16_regular.svg", curX + 8f, rowY + 10f, 14f, theme.TextSecondary);
                            GpuDraw.DrawText(gpu, cache, row.Title, textRect, theme.TextPrimary, 12f, bold: true, ellipsis: false);

                            if (showActions)
                            {
                                var delBtn = new GpuRect(curX + thisW - 24f, rowY + 6f, 20f, 22f);
                                icons.DrawIcon("ic_fluent_delete_16_regular.svg", delBtn.X + 3f, delBtn.Y + 4f, 13f, theme.TextMuted);
                                var delPath = row.DocPath;
                                _overlayTargets.Add((delBtn, () =>
                                {
                                    Program.ViewModel.DeleteGridRow(delPath);
                                    InvalidateGridCache();
                                }));

                                var openPill = new GpuRect(curX + thisW - 76f, rowY + 6f, 48f, 22f);
                                GpuDraw.FillRoundedRect(gpu, openPill, 4f, theme.SurfaceBackground);
                                GpuDraw.DrawRoundedRect(gpu, openPill, 4f, theme.Border, 1f);
                                GpuDraw.DrawText(gpu, cache, "OPEN", new GpuRect(openPill.X + 8f, openPill.Y + 4f, 34f, 14f),
                                    theme.TextSecondary, 10f, bold: true);
                            }
                        }
                        finally { GpuDraw.PopClip(gpu); }

                        var docPath = row.DocPath;
                            _overlayTargets.Add((new GpuRect(cellRect.X, cellRect.Y, Math.Max(12f, cellRect.Width - (showActions ? 26f : 0f)), cellRect.Height),
                                () => GridRowOpenRequested?.Invoke(docPath)));
                        if (hovered)
                        {
                            var editRect = new GpuRect(cellRect.X + 2f, cellRect.Y + 2f, Math.Max(8f, cellRect.Width - 4f), cellRect.Height - 4f);
                            _gridSelectionTargets.Add((editRect, true, row.RowId, query.Schema.Id, row.DocPath));
                        }
                    }
                    else if (p.Type is GridPropertyType.Status or GridPropertyType.Select)
                    {
                        var opt = p.Options?.FirstOrDefault(o =>
                            string.Equals(o.Id, val, StringComparison.OrdinalIgnoreCase) ||
                            string.Equals(o.Name, val, StringComparison.OrdinalIgnoreCase));
                        var label = opt?.Name ?? (val.Length > 0 ? val : "—");
                        var pillColor = OptionColor(opt?.Color ?? "gray", theme);
                        var pillRect = new GpuRect(curX + 8f, rowY + 6f, Math.Min(Math.Max(20f, thisW - 16f), Math.Max(46f, label.Length * 7.2f + 18f)), 22f);
                        GpuDraw.PushClip(gpu, cellRect);
                        try
                        {
                            GpuDraw.FillRoundedRect(gpu, pillRect, 11f, pillColor);
                            GpuDraw.DrawText(gpu, cache, label, new GpuRect(pillRect.X + 8f, pillRect.Y + 3f, Math.Max(8f, pillRect.Width - 12f), 16f),
                                theme.TextPrimary, 11f);
                        }
                        finally { GpuDraw.PopClip(gpu); }
                        var docPath = row.DocPath;
                        var propDef = p;
                        var curVal = val;
                        _overlayTargets.Add((cellRect, () => CycleSelectOption(docPath, propDef, curVal)));
                    }
                    else if (p.Type == GridPropertyType.Checkbox)
                    {
                        bool isChecked = string.Equals(val, "true", StringComparison.OrdinalIgnoreCase);
                        icons.DrawIcon(
                            isChecked ? "ic_fluent_checkbox_checked_16_regular.svg" : "ic_fluent_checkbox_unchecked_16_regular.svg",
                            curX + 12f, rowY + 9f, 16f, isChecked ? theme.Accent : theme.TextMuted);
                        var docPath = row.DocPath;
                        var propId = p.Id;
                        _overlayTargets.Add((cellRect, () =>
                        {
                            Program.ViewModel.ApplyGridRowUpdate(docPath, new Dictionary<string, string?> { [propId] = isChecked ? "false" : "true" });
                            InvalidateGridCache();
                        }));
                    }
                    else
                    {
                        if (string.Equals(p.AiAutofillPrompt, "__grid_ai_column__", StringComparison.Ordinal)
                            && cellRect.Contains(_hoverX, _hoverY))
                        {
                            var aiCell = new GpuRect(cellRect.X + cellRect.Width - 20f, cellRect.Y + 5f, 16f, 22f);
                            icons.DrawIcon("ic_fluent_sparkle_16_regular.svg", aiCell.X + 1f, aiCell.Y + 4f, 14f, theme.Accent);
                            var aiPath = row.DocPath;
                            var aiGrid = query.Schema.Id;
                            var aiProp = p.Id;
                            _overlayTargets.Add((aiCell, () => RunGridAiAutofillAsync(aiGrid, aiProp, aiPath)));
                        }
                bool isEditingCell = string.Equals(_gridCellDocPath, row.DocPath, StringComparison.OrdinalIgnoreCase)
                            && string.Equals(_gridCellPropId, p.Id, StringComparison.Ordinal);
                        if (isEditingCell)
                        {
                            GpuDraw.FillRect(gpu, cellRect, theme.SurfaceBackground);
                            GpuDraw.DrawRect(gpu, cellRect, theme.Accent, 1.25f);
                            var editRect = new GpuRect(curX + 10f, rowY + 8f, Math.Max(12f, thisW - 18f), Math.Max(16f, rowH - 14f));
                            GpuDraw.PushClip(gpu, editRect);
                            try
                            {
                                GpuDraw.DrawText(gpu, cache, _gridCellText.Length > 0 ? _gridCellText : "Type…",
                                    editRect, _gridCellText.Length > 0 ? theme.TextPrimary : theme.TextMuted, 11.5f, ellipsis: false);
                                float caretX = editRect.X + Math.Min(editRect.Width - 1f, _gridCellCaret * 6.3f);
                                GpuDraw.FillRect(gpu, new GpuRect(caretX, rowY + 10f, 1.25f, Math.Max(10f, rowH - 20f)), theme.Accent);
                            }
                            finally { GpuDraw.PopClip(gpu); }
                        }
                        else
                        {
                            if (cellRect.Contains(_hoverX, _hoverY))
                                GpuDraw.FillRect(gpu, cellRect, theme.HoverBackground);
                            var display = GridCellDisplayValue(p, val);
                            var textRect = new GpuRect(curX + 10f, rowY + 8f, Math.Max(12f, thisW - 18f), Math.Max(16f, rowH - 14f));
                            GpuDraw.PushClip(gpu, textRect);
                            try
                            {
                                GpuDraw.DrawText(gpu, cache, display.Length > 0 ? display : "—",
                                    textRect, display.Length > 0 ? theme.TextSecondary : theme.TextMuted, 11.5f, ellipsis: false);
                            }
                            finally { GpuDraw.PopClip(gpu); }

                            if (IsTextEditableProperty(p.Type))
                            {
                                var docPath = row.DocPath;
                                var propDef = p;
                                var seed = GridCellEditSeed(p, val);
                                int capturedRow = r;
                                int capturedCol = c;
                                _overlayTargets.Add((cellRect, () =>
                                {
                                    BeginGridCellEdit(query, row, propDef, seed, capturedRow, capturedCol);
                                }));
                            }
                        }
                    }

                    curX += thisW;
                }
            }
        }
        finally { GpuDraw.PopClip(gpu); }

        // Scrollbars
        if (maxScrollX > 0)
        {
            float sbY = y + viewportH - footerH - 7f;
            var track = new GpuRect(x + 6f, sbY, Math.Max(8f, w - 12f), 4f);
            GpuDraw.FillRoundedRect(gpu, track, 2f, theme.Border);
            float thumbW = Math.Max(24f, track.Width * (w / Math.Max(1f, colsTotalW)));
            float thumbX = track.X + (track.Width - thumbW) * (scroll.X / maxScrollX);
            GpuDraw.FillRoundedRect(gpu, new GpuRect(thumbX, sbY, thumbW, 4f), 2f, theme.TextMuted);
        }
        if (maxScrollY > 0)
        {
            var track = new GpuRect(x + w - 6f, bodyTop + 4f, 4f, Math.Max(8f, bodyH - 8f));
            GpuDraw.FillRoundedRect(gpu, track, 2f, theme.Border);
            float thumbH = Math.Max(24f, track.Height * (bodyH / Math.Max(1f, rowsTotalH)));
            float thumbY = track.Y + (track.Height - thumbH) * (scroll.Y / maxScrollY);
            GpuDraw.FillRoundedRect(gpu, new GpuRect(track.X, thumbY, 4f, thumbH), 2f, theme.TextMuted);
        }

        // "+ New page" footer row stays pinned to the bottom of the viewport.
        float footerY = y + viewportH - footerH;
        GpuDraw.DrawLine(gpu, x, footerY, x + w, footerY, theme.Border, 1f);
        var newPageRect = new GpuRect(x, footerY, w, footerH);
        if (newPageRect.Contains(_hoverX, _hoverY))
            GpuDraw.FillRect(gpu, newPageRect, theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, "+ New page", new GpuRect(x + 12f, footerY + 8f, 140f, 18f), theme.TextMuted, 11.5f);
        _overlayTargets.Add((newPageRect, () =>
        {
            var newPath = Program.ViewModel.Grids.CreateRow(query.Schema.Id, $"Items {query.Rows.Count + 1}");
            InvalidateGridCache();
            Program.ViewModel.NotifyGridChanged();
            GridRowOpenRequested?.Invoke(newPath);
        }));
    }

    private void RenderGridPopovers(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        GpuRect bounds,
        ThemePalette theme)
    {
        if (!_gridAddPropOpen && !_gridPropEditorOpen && !_gridAddViewOpen
            && !_gridFilterOpen && !_gridSortOpen && !_gridGroupOpen && !_gridTemplateOpen) return;

        var schema = Program.ViewModel.Grids.GetGrid(_gridPopoverGridId)?.Schema;
        if (schema is null)
        {
            CloseGridPopovers();
            return;
        }

        if (_gridFilterOpen) { RenderGridFilterPopover(gpu, cache, bounds, theme, schema); return; }
        if (_gridSortOpen) { RenderGridSortPopover(gpu, cache, bounds, theme, schema); return; }
        if (_gridGroupOpen) { RenderGridGroupPopover(gpu, cache, bounds, theme, schema); return; }
        if (_gridTemplateOpen) { RenderGridTemplatePopover(gpu, cache, bounds, theme, schema); return; }

        if (_gridAddViewOpen)
        {
            var layouts = new GridViewLayout[]
            {
                GridViewLayout.Table,
                GridViewLayout.Board,
                GridViewLayout.List,
                GridViewLayout.Gallery,
                GridViewLayout.Calendar,
                GridViewLayout.Timeline,
                GridViewLayout.Chart
            };
            float popW = 148f;
            float popH = 12f + layouts.Length * 26f;
            float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
            float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
            var popRect = new GpuRect(px, py, popW, popH);
            GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.92f);
            GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

            float iy = py + 6f;
            foreach (var layout in layouts)
            {
                var itemRect = new GpuRect(px + 6f, iy, popW - 12f, 24f);
                if (itemRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, itemRect, 4f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, $"{layout} view", new GpuRect(itemRect.X + 8f, itemRect.Y + 4f, itemRect.Width - 16f, 16f),
                    theme.TextPrimary, 11.5f);
                var capturedLayout = layout;
                _overlayTargets.Add((itemRect, () =>
                {
                    var newViewId = Program.ViewModel.Grids.AddView(schema.Id, capturedLayout);
                    if (newViewId is not null && !string.IsNullOrEmpty(_gridAddViewBlockId))
                        _document?.SetBlockMetadata(_gridAddViewBlockId, "viewId", newViewId);
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                    CloseGridPopovers();
                }));
                iy += 26f;
            }
            return;
        }

        if (_gridAddPropOpen)
        {
            var types = new (string Label, GridPropertyType Type, string? AiPrompt)[]
            {
                ("AI Summarize", GridPropertyType.Text, "Summarize this page in 1-2 sentences."),
                ("AI Translate", GridPropertyType.Text, "Translate the summary of this page."),
                ("Text", GridPropertyType.Text, null),
                ("Number", GridPropertyType.Number, null),
                ("Select", GridPropertyType.Select, null),
                ("Multi-select", GridPropertyType.MultiSelect, null),
                ("Status", GridPropertyType.Status, null),
                ("Date", GridPropertyType.Date, null),
                ("Checkbox", GridPropertyType.Checkbox, null),
                ("URL", GridPropertyType.Url, null),
                ("Email", GridPropertyType.Email, null),
                ("Phone", GridPropertyType.Phone, null),
                ("Files & media", GridPropertyType.Files, null),
                ("Formula", GridPropertyType.Formula, null),
                ("Text with AI autofill", GridPropertyType.Text, "__grid_ai_column__"),
                ("Number with AI autofill", GridPropertyType.Number, "__grid_ai_column__"),
                ("Relation", GridPropertyType.Relation, null),
                ("Rollup", GridPropertyType.Rollup, null)
            };

            var needle = _gridPropNameInput.Trim();
            float popW = 228f;
            float popH = 44f + types.Length * 24f + 12f;
            float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
            float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
            var popRect = new GpuRect(px, py, popW, popH);

            GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.92f);
            GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

            // Property name input box
            var inputRect = new GpuRect(px + 10f, py + 10f, popW - 20f, 26f);
            GpuDraw.FillRoundedRect(gpu, inputRect, 5f, theme.SurfaceBackground);
            GpuDraw.DrawRoundedRect(gpu, inputRect, 5f, theme.Accent, 1.25f);
            var inputDisplay = needle.Length > 0 ? needle : "Property name…";
            GpuDraw.DrawText(gpu, cache, inputDisplay, new GpuRect(inputRect.X + 8f, inputRect.Y + 5f, inputRect.Width - 14f, 16f),
                needle.Length > 0 ? theme.TextPrimary : theme.TextMuted, 11.5f);

            float itemY = py + 44f;
            for (int i = 0; i < types.Length; i++)
            {
                var (label, propType, aiPrompt) = types[i];
                var itemRect = new GpuRect(px + 8f, itemY, popW - 16f, 22f);
                if (itemRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, itemRect, 4f, theme.HoverBackground);

                bool isAi = aiPrompt is not null;
                icons.DrawIcon(isAi ? "ic_fluent_sparkle_16_regular.svg" : PropertyTypeIcon(propType),
                    itemRect.X + 8f, itemRect.Y + 4f, 14f, isAi ? theme.Accent : theme.TextSecondary);
                GpuDraw.DrawText(gpu, cache, label,
                    new GpuRect(itemRect.X + 26f, itemRect.Y + 3f, itemRect.Width - 32f, 16f),
                    isAi ? theme.Accent : theme.TextPrimary, 11.5f);

                _overlayTargets.Add((itemRect, () =>
                {
                    var finalName = _gridPropNameInput.Trim().Length > 0 ? _gridPropNameInput.Trim() : label;
                    var created = Program.ViewModel.Grids.AddProperty(schema.Id, finalName, propType,
                        aiPrompt == "__grid_ai_column__" ? null : aiPrompt);
                    if (created is not null && aiPrompt == "__grid_ai_column__")
                        Program.ViewModel.Grids.SetPropertyAiPrompt(schema.Id, created.Id, "__grid_ai_column__");
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                    CloseGridPopovers();
                }));
                itemY += 24f;
            }
        }
        else if (_gridPropEditorOpen)
        {
            var prop = schema.FindProperty(_gridPopoverPropId);
            if (prop is null)
            {
                CloseGridPopovers();
                return;
            }

            float popW = 228f;
            bool isTitle = prop.Type == GridPropertyType.Title;
            bool hasOpts = prop.Type is GridPropertyType.Status or GridPropertyType.Select or GridPropertyType.MultiSelect;
            bool hasFormula = prop.Type == GridPropertyType.Formula;
            bool hasAiPrompt = prop.Type is GridPropertyType.Text or GridPropertyType.Number;
            float popH = 112f + (hasOpts ? 32f : 0f) + (!isTitle ? 56f : 0f)
                + (hasFormula ? 48f : 0f) + (hasAiPrompt ? 48f : 0f);
            float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
            float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
            var popRect = new GpuRect(px, py, popW, popH);

            GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.92f);
            GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

            var nameRect = new GpuRect(px + 10f, py + 10f, popW - 20f, 26f);
            GpuDraw.FillRoundedRect(gpu, nameRect, 5f, theme.SurfaceBackground);
            GpuDraw.DrawRoundedRect(gpu, nameRect, 5f, theme.Accent, 1.25f);
                GpuDraw.DrawText(gpu, cache, _gridPropNameInput, new GpuRect(nameRect.X + 8f, nameRect.Y + 5f, nameRect.Width - 14f, 16f),
                theme.TextPrimary, 11.5f);

            var saveRect = new GpuRect(px + 10f, py + 42f, popW - 20f, 24f);
            GpuDraw.FillRoundedRect(gpu, saveRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, $"Save name  •  Type: {prop.Type}", new GpuRect(saveRect.X + 8f, saveRect.Y + 4f, saveRect.Width - 14f, 16f),
                theme.TextSecondary, 11f);
            _overlayTargets.Add((saveRect, () =>
            {
                Program.ViewModel.Grids.UpdateProperty(schema.Id, prop.Id, newName: _gridPropNameInput);
                if (hasFormula)
                    Program.ViewModel.Grids.SetPropertyFormula(schema.Id, prop.Id, _gridPropFormulaInput);
                if (hasAiPrompt)
                    Program.ViewModel.Grids.SetPropertyAiPrompt(schema.Id, prop.Id, _gridPropAiInput);
                InvalidateGridCache();
                Program.ViewModel.NotifyGridChanged();
                CloseGridPopovers();
            }));

            float curY = py + 72f;
        if (hasFormula)
            {
                var formulaRect = new GpuRect(px + 10f, curY, popW - 20f, 40f);
                GpuDraw.FillRoundedRect(gpu, formulaRect, 4f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, formulaRect, 4f, _gridPropField == 1 ? theme.Accent : theme.Border, 1f);
                GpuDraw.DrawText(gpu, cache,
                    _gridPropFormulaInput.Length > 0 ? _gridPropFormulaInput : "Formula (Tab to edit)",
                    new GpuRect(formulaRect.X + 7f, formulaRect.Y + 5f, formulaRect.Width - 14f, 30f),
                    _gridPropFormulaInput.Length > 0 ? theme.TextPrimary : theme.TextMuted, 10.5f, ellipsis: false);
                _overlayTargets.Add((formulaRect, () => _gridPropField = 1));
                curY += 44f;
            }
            if (hasAiPrompt)
            {
                var aiRect = new GpuRect(px + 10f, curY, popW - 20f, 40f);
                GpuDraw.FillRoundedRect(gpu, aiRect, 4f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, aiRect, 4f, _gridPropField == 2 ? theme.Accent : theme.Border, 1f);
                GpuDraw.DrawText(gpu, cache,
                    _gridPropAiInput.Length > 0 ? _gridPropAiInput : "AI autofill prompt (Tab to edit)",
                    new GpuRect(aiRect.X + 7f, aiRect.Y + 5f, aiRect.Width - 14f, 30f),
                    _gridPropAiInput.Length > 0 ? theme.TextPrimary : theme.TextMuted, 10.5f, ellipsis: false);
                _overlayTargets.Add((aiRect, () => _gridPropField = 2));
                curY += 44f;
            }
            if (hasOpts)
            {
                var addOptRect = new GpuRect(px + 10f, curY, popW - 20f, 24f);
                if (addOptRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, addOptRect, 4f, theme.HoverBackground);
                GpuDraw.DrawText(gpu, cache, $"+ Add option ({prop.Options?.Count ?? 0})", new GpuRect(addOptRect.X + 8f, addOptRect.Y + 4f, addOptRect.Width - 14f, 16f),
                    theme.TextPrimary, 11.5f);
                _overlayTargets.Add((addOptRect, () =>
                {
                    var opts = prop.Options?.ToList() ?? new List<GridSelectOption>();
                    int n = 1;
                    while (opts.Any(o => string.Equals(o.Id, $"opt_{n}", StringComparison.OrdinalIgnoreCase))) n++;
                    opts.Add(new GridSelectOption($"opt_{n}", $"Option {n}", "blue"));
                    Program.ViewModel.Grids.UpdateProperty(schema.Id, prop.Id, newOptions: opts);
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                }));
                curY += 28f;
            }

            if (!isTitle)
            {
                var dupRect = new GpuRect(px + 10f, curY, popW - 20f, 24f);
                if (dupRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, dupRect, 4f, theme.HoverBackground);
                icons.DrawIcon("ic_fluent_copy_16_regular.svg", dupRect.X + 8f, dupRect.Y + 5f, 14f, theme.TextSecondary);
                GpuDraw.DrawText(gpu, cache, "Duplicate property", new GpuRect(dupRect.X + 26f, dupRect.Y + 4f, dupRect.Width - 32f, 16f),
                    theme.TextPrimary, 11.5f);
                _overlayTargets.Add((dupRect, () =>
                {
                    Program.ViewModel.Grids.DuplicateProperty(schema.Id, prop.Id);
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                    CloseGridPopovers();
                }));
                curY += 26f;

                var delRect = new GpuRect(px + 10f, curY, popW - 20f, 24f);
                if (delRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, delRect, 4f, new GpuColor(0.82f, 0.24f, 0.28f, 0.22f));
                icons.DrawIcon("ic_fluent_delete_16_regular.svg", delRect.X + 8f, delRect.Y + 5f, 14f, new GpuColor(0.90f, 0.32f, 0.35f, 1f));
                GpuDraw.DrawText(gpu, cache, "Delete property", new GpuRect(delRect.X + 26f, delRect.Y + 4f, delRect.Width - 32f, 16f),
                    new GpuColor(0.90f, 0.32f, 0.35f, 1f), 11.5f);
                _overlayTargets.Add((delRect, () =>
                {
                    Program.ViewModel.Grids.DeleteProperty(schema.Id, prop.Id);
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                    CloseGridPopovers();
                }));
                curY += 28f;
            }

            var closeRect = new GpuRect(px + 10f, curY, popW - 20f, 22f);
            GpuDraw.DrawText(gpu, cache, "Close (Esc)", new GpuRect(closeRect.X + 8f, closeRect.Y + 3f, closeRect.Width - 14f, 16f),
                theme.TextMuted, 10.5f);
            _overlayTargets.Add((closeRect, CloseGridPopovers));
        }
    }

    // ---- Filter builder / sort / group / template popovers ----

    private void CommitFilterDraft()
    {
        if (_gridPopoverGridId.Length == 0 || _gridActiveViewId.Length == 0) return;
        Program.ViewModel.Grids.SetViewFilters(_gridPopoverGridId, _gridActiveViewId, _gridFilterDraft, _gridFilterConjunction);
        InvalidateGridCache();
        Program.ViewModel.NotifyGridChanged();
    }

    private void CommitSortDraft()
    {
        if (_gridPopoverGridId.Length == 0 || _gridActiveViewId.Length == 0) return;
        Program.ViewModel.Grids.SetViewSorts(_gridPopoverGridId, _gridActiveViewId, _gridSortDraft);
        InvalidateGridCache();
        Program.ViewModel.NotifyGridChanged();
    }

    private static string[] FilterOperatorsFor(GridPropertyType type) => type switch
    {
        GridPropertyType.Checkbox => new[] { "checked", "unchecked" },
        GridPropertyType.Number or GridPropertyType.Rollup => new[] { "equals", "gt", "lt", "is_empty", "is_not_empty" },
        GridPropertyType.Date => new[] { "equals", "before", "after", "on_or_before", "on_or_after", "is_empty", "is_not_empty" },
        GridPropertyType.MultiSelect => new[] { "contains", "not_contains", "is_empty", "is_not_empty" },
        _ => new[] { "equals", "not_equals", "contains", "not_contains", "is_empty", "is_not_empty" }
    };

    private static string FilterOpLabel(string op) => op switch
    {
        "equals" => "is",
        "not_equals" => "is not",
        "contains" => "contains",
        "not_contains" => "does not contain",
        "is_empty" => "is empty",
        "is_not_empty" => "is not empty",
        "checked" => "is checked",
        "unchecked" => "is unchecked",
        "gt" => "greater than",
        "lt" => "less than",
        "before" => "before",
        "after" => "after",
        "on_or_before" => "on or before",
        "on_or_after" => "on or after",
        _ => op
    };

    private static bool FilterOpNeedsValue(string op)
        => op is not ("is_empty" or "is_not_empty" or "checked" or "unchecked");

    private static string DefaultFilterValue(GridPropertyDefinition prop)
        => prop.Options is { Count: > 0 } ? prop.Options[0].Id : string.Empty;

    private void RenderGridFilterPopover(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, GridSchema schema)
    {
        const float popW = 384f;
        var popH = 46f + _gridFilterDraft.Count * 32f + 36f;
        float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
        float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
        var popRect = new GpuRect(px, py, popW, popH);
        GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.95f);
        GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

        GpuDraw.DrawText(gpu, cache, "Filters", new GpuRect(px + 12f, py + 10f, 80f, 18f), theme.TextPrimary, 12.5f, bold: true);
        var conjRect = new GpuRect(px + popW - 118f, py + 8f, 106f, 22f);
        GpuDraw.FillRoundedRect(gpu, conjRect, 5f, theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, _gridFilterConjunction == "or" ? "Match ANY" : "Match ALL",
            new GpuRect(conjRect.X + 8f, conjRect.Y + 4f, conjRect.Width - 12f, 16f), theme.TextSecondary, 11f);
        _overlayTargets.Add((conjRect, () =>
        {
            _gridFilterConjunction = _gridFilterConjunction == "or" ? "and" : "or";
            CommitFilterDraft();
        }));

        var allProps = new List<GridPropertyDefinition> { new("title", "Title", GridPropertyType.Title) };
        allProps.AddRange(schema.Properties);
        GridPropertyDefinition PropOf(GridFilterRule r)
            => allProps.FirstOrDefault(p => p.Id == r.PropertyId) ?? allProps[0];

        float ry = py + 40f;
        for (var i = 0; i < _gridFilterDraft.Count; ++i)
        {
            var rule = _gridFilterDraft[i];
            var prop = PropOf(rule);
            var capturedIndex = i;

            var propRect = new GpuRect(px + 10f, ry, 92f, 26f);
            GpuDraw.FillRoundedRect(gpu, propRect, 5f, theme.SurfaceBackground);
            GpuDraw.DrawText(gpu, cache, prop.Name, new GpuRect(propRect.X + 7f, propRect.Y + 5f, propRect.Width - 10f, 16f), theme.TextPrimary, 11f);
            _overlayTargets.Add((propRect, () =>
            {
                var idx = allProps.FindIndex(p => p.Id == _gridFilterDraft[capturedIndex].PropertyId);
                var next = allProps[(idx + 1) % allProps.Count];
                _gridFilterDraft[capturedIndex] = new GridFilterRule(next.Id, FilterOperatorsFor(next.Type)[0], DefaultFilterValue(next));
                CommitFilterDraft();
            }));

            var opRect = new GpuRect(px + 106f, ry, 104f, 26f);
            GpuDraw.FillRoundedRect(gpu, opRect, 5f, theme.SurfaceBackground);
            GpuDraw.DrawText(gpu, cache, FilterOpLabel(rule.Operator), new GpuRect(opRect.X + 7f, opRect.Y + 5f, opRect.Width - 10f, 16f), theme.TextSecondary, 11f);
            _overlayTargets.Add((opRect, () =>
            {
                var ops = FilterOperatorsFor(PropOf(_gridFilterDraft[capturedIndex]).Type);
                var cur = Array.IndexOf(ops, _gridFilterDraft[capturedIndex].Operator);
                var nextOp = ops[(cur + 1) % ops.Length];
                _gridFilterDraft[capturedIndex] = _gridFilterDraft[capturedIndex] with { Operator = nextOp };
                CommitFilterDraft();
            }));

            var valueRect = new GpuRect(px + 214f, ry, 122f, 26f);
            if (FilterOpNeedsValue(rule.Operator))
            {
                GpuDraw.FillRoundedRect(gpu, valueRect, 5f, theme.SurfaceBackground);
                var isActive = _gridFilterActiveRule == i;
                GpuDraw.DrawRoundedRect(gpu, valueRect, 5f, isActive ? theme.Accent : theme.Border, isActive ? 1.25f : 1f);
                string display;
                if (prop.Options is { Count: > 0 } && rule.Operator is "equals" or "not_equals" or "contains" or "not_contains")
                {
                    display = prop.Options.FirstOrDefault(o => o.Id == rule.Value)?.Name ?? "(empty)";
                    _overlayTargets.Add((valueRect, () =>
                    {
                        var r = _gridFilterDraft[capturedIndex];
                        var p2 = PropOf(r);
                        if (p2.Options is not { Count: > 0 }) return;
                        var opts = p2.Options;
                        var idx = opts.ToList().FindIndex(o => o.Id == r.Value);
                        var nextVal = idx + 1 < opts.Count ? opts[idx + 1].Id : string.Empty;
                        _gridFilterDraft[capturedIndex] = r with { Value = nextVal };
                        CommitFilterDraft();
                    }));
                }
                else
                {
                    display = rule.Value.Length > 0 ? rule.Value : (prop.Type == GridPropertyType.Date ? "yyyy-MM-dd" : "Value…");
                    _overlayTargets.Add((valueRect, () => _gridFilterActiveRule = capturedIndex));
                }
                GpuDraw.DrawText(gpu, cache, display, new GpuRect(valueRect.X + 7f, valueRect.Y + 5f, valueRect.Width - 12f, 16f),
                    rule.Value.Length > 0 ? theme.TextPrimary : theme.TextMuted, 11f);
            }
            else
            {
                GpuDraw.DrawText(gpu, cache, "—", new GpuRect(valueRect.X + 7f, valueRect.Y + 5f, 20f, 16f), theme.TextMuted, 11f);
            }

            var delRect = new GpuRect(px + popW - 34f, ry, 24f, 26f);
            GpuDraw.DrawText(gpu, cache, "×", new GpuRect(delRect.X + 4f, delRect.Y + 4f, 16f, 16f),
                delRect.Contains(_hoverX, _hoverY) ? GpuColor.FromHex(0xEF4444) : theme.TextMuted, 13f);
            _overlayTargets.Add((delRect, () =>
            {
                _gridFilterDraft.RemoveAt(capturedIndex);
                if (_gridFilterActiveRule == capturedIndex) _gridFilterActiveRule = -1;
                else if (_gridFilterActiveRule > capturedIndex) --_gridFilterActiveRule;
                CommitFilterDraft();
            }));

            ry += 32f;
        }

        var addRect = new GpuRect(px + 10f, ry + 2f, 120f, 24f);
        if (addRect.Contains(_hoverX, _hoverY))
            GpuDraw.FillRoundedRect(gpu, addRect, 5f, theme.HoverBackground);
        GpuDraw.DrawText(gpu, cache, "+ Add filter", new GpuRect(addRect.X + 8f, addRect.Y + 4f, 100f, 16f), theme.TextPrimary, 11.5f);
        _overlayTargets.Add((addRect, () =>
        {
            var first = schema.Properties.FirstOrDefault() ?? new GridPropertyDefinition("title", "Title", GridPropertyType.Title);
            _gridFilterDraft.Add(new GridFilterRule(first.Id, FilterOperatorsFor(first.Type)[0], DefaultFilterValue(first)));
            CommitFilterDraft();
        }));
    }

    private void RenderGridSortPopover(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, GridSchema schema)
    {
        const float popW = 260f;
        var unused = schema.Properties.Where(p => !_gridSortDraft.Any(s => s.PropertyId == p.Id)).ToList();
        var shownUnused = Math.Min(unused.Count, 8);
        var popH = 40f + _gridSortDraft.Count * 28f + 26f + shownUnused * 24f + 12f;
        float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
        float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
        var popRect = new GpuRect(px, py, popW, popH);
        GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.95f);
        GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

        GpuDraw.DrawText(gpu, cache, "Sorts", new GpuRect(px + 12f, py + 10f, 80f, 18f), theme.TextPrimary, 12.5f, bold: true);
        float ry = py + 38f;
        for (var i = 0; i < _gridSortDraft.Count; ++i)
        {
            var sort = _gridSortDraft[i];
            var prop = schema.FindProperty(sort.PropertyId);
            var capturedIndex = i;
            GpuDraw.DrawText(gpu, cache, prop?.Name ?? sort.PropertyId,
                new GpuRect(px + 12f, ry + 4f, 110f, 16f), theme.TextPrimary, 11.5f);
            var dirRect = new GpuRect(px + 126f, ry, 56f, 24f);
            GpuDraw.FillRoundedRect(gpu, dirRect, 5f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, sort.Descending ? "Desc" : "Asc",
                new GpuRect(dirRect.X + 8f, dirRect.Y + 4f, 44f, 16f), theme.TextSecondary, 11f, bold: true);
            _overlayTargets.Add((dirRect, () =>
            {
                var s = _gridSortDraft[capturedIndex];
                _gridSortDraft[capturedIndex] = s with { Descending = !s.Descending };
                CommitSortDraft();
            }));
            var delRect = new GpuRect(px + popW - 34f, ry, 24f, 24f);
            GpuDraw.DrawText(gpu, cache, "×", new GpuRect(delRect.X + 4f, delRect.Y + 3f, 16f, 16f),
                delRect.Contains(_hoverX, _hoverY) ? GpuColor.FromHex(0xEF4444) : theme.TextMuted, 13f);
            _overlayTargets.Add((delRect, () =>
            {
                _gridSortDraft.RemoveAt(capturedIndex);
                CommitSortDraft();
            }));
            ry += 28f;
        }

        GpuDraw.DrawText(gpu, cache, "ADD SORT", new GpuRect(px + 12f, ry + 4f, 120f, 14f), theme.TextMuted, 10f, bold: true);
        ry += 24f;
        for (var i = 0; i < shownUnused; ++i)
        {
            var prop = unused[i];
            var rowRect = new GpuRect(px + 10f, ry, popW - 20f, 22f);
            if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, prop.Name, new GpuRect(rowRect.X + 8f, rowRect.Y + 3f, rowRect.Width - 16f, 16f), theme.TextPrimary, 11.5f);
            var capturedId = prop.Id;
            _overlayTargets.Add((rowRect, () =>
            {
                _gridSortDraft.Add(new GridSortRule(capturedId, Descending: false));
                CommitSortDraft();
            }));
            ry += 24f;
        }
    }

    private void RenderGridGroupPopover(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, GridSchema schema)
    {
        const float popW = 220f;
        var popH = 44f + (schema.Properties.Count + 1) * 24f;
        float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
        float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
        var popRect = new GpuRect(px, py, popW, popH);
        GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.95f);
        GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

        GpuDraw.DrawText(gpu, cache, "Group by", new GpuRect(px + 12f, py + 10f, 120f, 18f), theme.TextPrimary, 12.5f, bold: true);
        var view = schema.FindView(_gridActiveViewId);
        var current = view?.GroupByPropertyId;

        float ry = py + 38f;
        void GroupRow(string? propId, string label)
        {
            var rowRect = new GpuRect(px + 8f, ry, popW - 16f, 22f);
            if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, label, new GpuRect(rowRect.X + 8f, rowRect.Y + 3f, rowRect.Width - 36f, 16f), theme.TextPrimary, 11.5f);
            if (string.Equals(current, propId, StringComparison.Ordinal))
                GpuDraw.DrawText(gpu, cache, "✓", new GpuRect(rowRect.X + rowRect.Width - 24f, rowRect.Y + 3f, 16f, 16f), theme.Accent, 12f, bold: true);
            _overlayTargets.Add((rowRect, () =>
            {
                Program.ViewModel.Grids.SetViewGroupBy(schema.Id, _gridActiveViewId, propId);
                InvalidateGridCache();
                Program.ViewModel.NotifyGridChanged();
                CloseGridPopovers();
            }));
            ry += 24f;
        }

        GroupRow(null, "None");
        foreach (var prop in schema.Properties)
            GroupRow(prop.Id, prop.Name);
    }

    private void RenderGridTemplatePopover(GpuDevice gpu, TextLayoutCache cache, GpuRect bounds, ThemePalette theme, GridSchema schema)
    {
        const float popW = 280f;
        var templates = schema.Templates;
        var saveRows = _gridTemplateRows.Take(8).ToList();
        var popH = 40f + templates.Count * 26f + 28f + 30f + saveRows.Count * 24f + 12f;
        float px = Math.Clamp(_gridPopoverAnchor.X, bounds.X + 8f, Math.Max(bounds.X + 8f, bounds.X + bounds.Width - popW - 8f));
        float py = Math.Clamp(_gridPopoverAnchor.Y + _gridPopoverAnchor.Height + 4f, bounds.Y + 8f, Math.Max(bounds.Y + 8f, bounds.Y + bounds.Height - popH - 8f));
        var popRect = new GpuRect(px, py, popW, popH);
        GpuDraw.FillNeumorphicRaised(gpu, popRect, 8f, theme, meshOpacity: 0.95f);
        GpuDraw.DrawRoundedRect(gpu, popRect, 8f, theme.Border, 1f);

        GpuDraw.DrawText(gpu, cache, "New row from template", new GpuRect(px + 12f, py + 10f, 200f, 18f), theme.TextPrimary, 12.5f, bold: true);
        float ry = py + 36f;
        if (templates.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "No templates yet — save a row below.",
                new GpuRect(px + 12f, ry + 2f, popW - 24f, 16f), theme.TextMuted, 11f);
            ry += 22f;
        }
        foreach (var template in templates)
        {
            var rowRect = new GpuRect(px + 8f, ry, popW - 16f, 24f);
            if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, template.Name, new GpuRect(rowRect.X + 8f, rowRect.Y + 4f, rowRect.Width - 40f, 16f), theme.TextPrimary, 11.5f);
            var delRect = new GpuRect(rowRect.X + rowRect.Width - 26f, ry + 2f, 20f, 20f);
            GpuDraw.DrawText(gpu, cache, "×", new GpuRect(delRect.X + 3f, delRect.Y + 2f, 14f, 14f),
                delRect.Contains(_hoverX, _hoverY) ? GpuColor.FromHex(0xEF4444) : theme.TextMuted, 12f);
            var capturedTemplate = template;
            _overlayTargets.Add((delRect, () =>
            {
                Program.ViewModel.Grids.DeleteTemplate(schema.Id, capturedTemplate.Id);
                InvalidateGridCache();
                Program.ViewModel.NotifyGridChanged();
            }));
            _overlayTargets.Add((new GpuRect(rowRect.X, rowRect.Y, rowRect.Width - 28f, rowRect.Height), () =>
            {
                var newPath = Program.ViewModel.Grids.CreateRowFromTemplate(
                    schema.Id, capturedTemplate.Id, $"Items {_gridTemplateRows.Count + 1}");
                InvalidateGridCache();
                Program.ViewModel.NotifyGridChanged();
                CloseGridPopovers();
                GridRowOpenRequested?.Invoke(newPath);
            }));
            ry += 26f;
        }

        GpuDraw.DrawLine(gpu, px + 10f, ry + 4f, px + popW - 10f, ry + 4f, theme.Border, 0.5f);
        ry += 10f;
        GpuDraw.DrawText(gpu, cache, "Save a row as template", new GpuRect(px + 12f, ry, popW - 24f, 16f), theme.TextSecondary, 11f, bold: true);
        ry += 20f;
        var nameRect = new GpuRect(px + 10f, ry, popW - 20f, 24f);
        GpuDraw.FillRoundedRect(gpu, nameRect, 5f, theme.SurfaceBackground);
        GpuDraw.DrawRoundedRect(gpu, nameRect, 5f, theme.Accent, 1.25f);
        GpuDraw.DrawText(gpu, cache,
            _gridTemplateNameInput.Length > 0 ? _gridTemplateNameInput : "Template name (optional)",
            new GpuRect(nameRect.X + 8f, nameRect.Y + 4f, nameRect.Width - 14f, 16f),
            _gridTemplateNameInput.Length > 0 ? theme.TextPrimary : theme.TextMuted, 11.5f);
        ry += 28f;

        foreach (var row in saveRows)
        {
            var rowRect = new GpuRect(px + 8f, ry, popW - 16f, 22f);
            if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 4f, theme.HoverBackground);
            GpuDraw.DrawText(gpu, cache, $"Save \u201C{row.Title}\u201D" as string,
                new GpuRect(rowRect.X + 8f, rowRect.Y + 3f, rowRect.Width - 16f, 16f), theme.TextPrimary, 11.5f);
            var docPath = row.DocPath;
            _overlayTargets.Add((rowRect, () =>
            {
                var name = _gridTemplateNameInput.Trim().Length > 0 ? _gridTemplateNameInput.Trim() : null;
                if (Program.ViewModel.Grids.SaveTemplateFromRow(schema.Id, docPath, name) is not null
                    && _document is not null)
                    _document.Status = "Template saved";
                CloseGridPopovers();
            }));
            ry += 24f;
        }
    }

    // ---- Timeline & chart views ----

    private static float MeasureTimelineHeight(GridQueryResult query)
        => Math.Min(420f, 58f + query.Rows.Count * 28f);

    private bool TryStartTimelineDrag(float x, float y)
    {
        foreach (var bar in _timelineBars.Values)
        {
            if (!bar.Rect.Contains(x, y)) continue;
            _timelineDragDocPath = bar.DocPath;
            _timelineDragStartX = x;
            _timelineDragDayWidth = bar.DayWidth;
            _timelineDragDeltaDays = 0;
            _timelineDragStartPropId = bar.StartPropId;
            _timelineDragEndPropId = bar.EndPropId;
            _timelineDragOrigStart = bar.Start;
            _timelineDragOrigEnd = bar.End;
            return true;
        }
        return false;
    }

    private bool TryMoveTimelineDrag(float x)
    {
        if (_timelineDragDocPath is null || _timelineDragDayWidth <= 0) return false;
        _timelineDragDeltaDays = (int)Math.Round((x - _timelineDragStartX) / _timelineDragDayWidth);
        return true;
    }

    private void CommitTimelineDrag()
    {
        if (_timelineDragDocPath is null) return;
        var docPath = _timelineDragDocPath;
        var delta = _timelineDragDeltaDays;
        var startPropId = _timelineDragStartPropId;
        var endPropId = _timelineDragEndPropId;
        var origStart = _timelineDragOrigStart;
        var origEnd = _timelineDragOrigEnd;
        _timelineDragDocPath = null;
        _timelineDragDeltaDays = 0;
        if (delta == 0)
        {
            GridRowOpenRequested?.Invoke(docPath);
            return;
        }
        var updates = new Dictionary<string, string?>
        {
            [startPropId] = origStart.AddDays(delta).ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)
        };
        if (endPropId is not null)
            updates[endPropId] = origEnd.AddDays(delta).ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
        Program.ViewModel.ApplyGridRowUpdate(docPath, updates);
        InvalidateGridCache();
        Program.ViewModel.NotifyGridChanged();
    }

    private void RenderTimelineGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        GridQueryResult query,
        float x,
        float y,
        float w,
        float h,
        ThemePalette theme)
    {
        var schema = query.Schema;
        var dateProps = schema.Properties.Where(p => p.Type == GridPropertyType.Date).ToList();
        if (dateProps.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "Add a Date property to use the Timeline view.",
                new GpuRect(x + 12f, y + 16f, w - 24f, 18f), theme.TextMuted, 12f);
            return;
        }
        var startProp = dateProps[0];
        var endProp = dateProps.Count > 1 ? dateProps[1] : null;

        static bool TryDate(GridRowView row, string propId, out DateTime dt)
        {
            dt = default;
            return row.Values.TryGetValue(propId, out var v)
                   && DateTime.TryParse(v, CultureInfo.InvariantCulture, DateTimeStyles.AllowWhiteSpaces, out dt);
        }

        var items = new List<(GridRowView Row, DateTime Start, DateTime End)>();
        foreach (var row in query.Rows)
        {
            if (!TryDate(row, startProp.Id, out var s)) continue;
            var e = s;
            if (endProp is not null && TryDate(row, endProp.Id, out var ev) && ev > s) e = ev;
            items.Add((row, s.Date, e.Date));
        }
        if (items.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "No rows with dates in this view.",
                new GpuRect(x + 12f, y + 16f, w - 24f, 18f), theme.TextMuted, 12f);
            return;
        }

        var min = items.Min(i => i.Start).AddDays(-2);
        var max = items.Max(i => i.End).AddDays(2);
        var totalDays = Math.Max(1, (max - min).TotalDays);
        const float labelW = 150f;
        var chartX = x + labelW;
        var chartW = Math.Max(60f, w - labelW - 16f);
        var dayW = chartW / totalDays;

        var stepDays = totalDays > 120 ? 30 : totalDays > 42 ? 7 : totalDays > 14 ? 3 : 1;
        for (var d = min; d <= max; d = d.AddDays(stepDays))
        {
            var tx = (float)(chartX + (d - min).TotalDays * dayW);
            GpuDraw.DrawLine(gpu, tx, y + 34f, tx, y + h - 8f, theme.Border, 0.5f);
            var label = stepDays >= 30
                ? d.ToString("MMM yyyy", CultureInfo.InvariantCulture)
                : d.ToString("MMM d", CultureInfo.InvariantCulture);
            GpuDraw.DrawText(gpu, cache, label, new GpuRect(tx + 2f, y + 8f, 70f, 14f), theme.TextMuted, 10f);
        }

        _timelineBars.Clear();
        var ry = y + 42f;
        foreach (var (row, start, end) in items)
        {
            if (ry > y + h - 24f) break;
            var group = query.Groups.FirstOrDefault(g => g.Key != "all" && g.Rows.Contains(row));
            var color = group is not null ? OptionColor(group.Color, theme) : theme.Accent;
            GpuDraw.DrawText(gpu, cache, row.Title,
                new GpuRect(x + 8f, ry + 3f, labelW - 14f, 16f), theme.TextPrimary, 11.5f, bold: true);
            var bx = chartX + (start - min).TotalDays * dayW;
            var bw = Math.Max(dayW, (end - start).TotalDays * dayW);
            if (_timelineDragDocPath == row.DocPath && _timelineDragDayWidth > 0)
                bx += _timelineDragDeltaDays * _timelineDragDayWidth;
            var barRect = new GpuRect((float)bx, ry, (float)bw, 20f);
            GpuDraw.FillRoundedRect(gpu, barRect, 6f, color);
            _timelineBars[row.DocPath] = new TimelineBar(row.DocPath, barRect, startProp.Id, endProp?.Id, start, end, dayW);
            var openPath = row.DocPath;
            _overlayTargets.Add((barRect, () => GridRowOpenRequested?.Invoke(openPath)));
            ry += 28f;
        }
    }

    private void RenderChartGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        GridQueryResult query,
        float x,
        float y,
        float w,
        float h,
        ThemePalette theme)
    {
        var groups = query.Groups;
        if (groups.Count == 1 && groups[0].Key == "all")
        {
            var prop = (query.ActiveView.GroupByPropertyId is { } gid ? query.Schema.FindProperty(gid) : null)
                       ?? query.Schema.Properties.FirstOrDefault(p =>
                           p.Type is GridPropertyType.Status or GridPropertyType.Select or GridPropertyType.MultiSelect);
            if (prop is not null)
            {
                var built = new List<GridGroupView>();
                var byKey = new Dictionary<string, GridGroupView>(StringComparer.OrdinalIgnoreCase);
                if (prop.Options is { Count: > 0 })
                {
                    foreach (var opt in prop.Options)
                    {
                        var g = new GridGroupView(opt.Id, opt.Name, opt.Color, new List<GridRowView>());
                        built.Add(g);
                        byKey[opt.Id] = g;
                        byKey[opt.Name] = g;
                    }
                }
                var none = new GridGroupView(string.Empty, "No " + prop.Name, "gray", new List<GridRowView>());
                foreach (var row in query.Rows)
                {
                    row.Values.TryGetValue(prop.Id, out var v);
                    if (!string.IsNullOrWhiteSpace(v) && byKey.TryGetValue(v, out var existing))
                        existing.Rows.Add(row);
                    else if (!string.IsNullOrWhiteSpace(v))
                    {
                        var dyn = new GridGroupView(v, v, "gray", new List<GridRowView> { row });
                        built.Add(dyn);
                        byKey[v] = dyn;
                    }
                    else none.Rows.Add(row);
                }
                if (none.Rows.Count > 0) built.Add(none);
                groups = built;
            }
        }

        if (groups.Count == 0 || query.Rows.Count == 0)
        {
            GpuDraw.DrawText(gpu, cache, "No data to chart.",
                new GpuRect(x + 12f, y + 16f, w - 24f, 18f), theme.TextMuted, 12f);
            return;
        }

        var maxCount = Math.Max(1, groups.Max(g => g.Rows.Count));
        const float leftPad = 36f;
        const float bottomPad = 48f;
        const float topPad = 34f;
        var chartX = x + leftPad;
        var chartW = Math.Max(40f, w - leftPad - 16f);
        var baseline = y + h - bottomPad;
        var chartH = Math.Max(40f, h - topPad - bottomPad);
        GpuDraw.DrawLine(gpu, chartX, baseline, chartX + chartW, baseline, theme.Border, 1f);

        var slotW = chartW / groups.Count;
        var barW = Math.Min(72f, slotW * 0.62f);
        for (var i = 0; i < groups.Count; ++i)
        {
            var g = groups[i];
            var bh = chartH * g.Rows.Count / maxCount;
            var bx = chartX + i * slotW + (slotW - barW) / 2f;
            var barRect = new GpuRect(bx, baseline - (float)bh, barW, (float)bh);
            GpuDraw.FillRoundedRect(gpu, barRect, 4f, OptionColor(g.Color, theme));
            GpuDraw.DrawText(gpu, cache, g.Rows.Count.ToString(CultureInfo.InvariantCulture),
                new GpuRect(bx, baseline - (float)bh - 18f, barW, 14f), theme.TextPrimary, 11f, bold: true);
            GpuDraw.DrawText(gpu, cache, g.Label,
                new GpuRect(chartX + i * slotW + 2f, baseline + 6f, slotW - 4f, 14f), theme.TextMuted, 10.5f);
        }
    }

    private void RenderBoardGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        GridQueryResult query,
        float x,
        float y,
        float w,
        float h,
        ThemePalette theme)
    {
        var groups = query.Groups;
        if (groups.Count == 0) return;

        float gap = 10f;
        float colW = Math.Max(130f, (w - gap * (groups.Count + 1)) / groups.Count);
        float curX = x + gap;
        var groupPropId = query.ActiveView.GroupByPropertyId
            ?? query.Schema.Properties.FirstOrDefault(p => p.Type is GridPropertyType.Status or GridPropertyType.Select)?.Id
            ?? "status";

        for (int gIdx = 0; gIdx < groups.Count; gIdx++)
        {
            var g = groups[gIdx];
            var colRect = new GpuRect(curX, y + 8f, colW, h - 16f);
            GpuDraw.FillRoundedRect(gpu, colRect, 6f, new GpuColor(theme.HoverBackground.R, theme.HoverBackground.G, theme.HoverBackground.B, 0.35f));

            var badgeRect = new GpuRect(curX + 8f, y + 14f, Math.Min(colW - 16f, g.Label.Length * 7.2f + 26f), 20f);
            GpuDraw.FillRoundedRect(gpu, badgeRect, 10f, OptionColor(g.Color, theme));
            GpuDraw.DrawText(gpu, cache, $"{g.Label} ({g.Rows.Count})", new GpuRect(badgeRect.X + 8f, badgeRect.Y + 2f, badgeRect.Width - 10f, 16f),
                theme.TextPrimary, 11f, bold: true);

            float cardY = y + 42f;
            foreach (var row in g.Rows)
            {
                var cardRect = new GpuRect(curX + 8f, cardY, colW - 16f, 52f);
                GpuDraw.FillRoundedRect(gpu, cardRect, 6f, cardRect.Contains(_hoverX, _hoverY) ? theme.HoverBackground : theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, cardRect, 6f, theme.Border, 1f);
                GpuDraw.DrawText(gpu, cache, row.Title, new GpuRect(cardRect.X + 8f, cardRect.Y + 7f, cardRect.Width - 32f, 18f),
                    theme.TextPrimary, 12f, bold: true);

                if (groups.Count > 1)
                {
                    var nextGroup = groups[(gIdx + 1) % groups.Count];
                    var moveRect = new GpuRect(cardRect.X + cardRect.Width - 24f, cardRect.Y + 6f, 18f, 18f);
                    icons.DrawIcon("ic_fluent_chevron_right_16_regular.svg", moveRect.X + 2f, moveRect.Y + 2f, 14f, theme.TextMuted);
                    var docPath = row.DocPath;
                    var nextKey = nextGroup.Key;
                    _overlayTargets.Add((moveRect, () =>
                    {
                        Program.ViewModel.ApplyGridRowUpdate(docPath, new Dictionary<string, string?> { [groupPropId] = nextKey });
                        InvalidateGridCache();
                    }));
                }

                row.Values.TryGetValue("due", out var due);
                if (!string.IsNullOrWhiteSpace(due))
                {
                    GpuDraw.DrawText(gpu, cache, due, new GpuRect(cardRect.X + 8f, cardRect.Y + 28f, cardRect.Width - 16f, 16f),
                        theme.TextMuted, 10.5f);
                }

                var openPath = row.DocPath;
                _overlayTargets.Add((new GpuRect(cardRect.X, cardRect.Y, cardRect.Width - 26f, cardRect.Height), () =>
                {
                    GridRowOpenRequested?.Invoke(openPath);
                }));
                cardY += 60f;
            }

            curX += colW + gap;
        }
    }

    private void RenderListGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        GridQueryResult query,
        float x,
        float y,
        float w,
        ThemePalette theme)
    {
        float rowY = y + 8f;
        foreach (var row in query.Rows)
        {
            var rowRect = new GpuRect(x + 8f, rowY, w - 16f, 30f);
            if (rowRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, rowRect, 5f, theme.HoverBackground);
            icons.DrawIcon("ic_fluent_document_16_regular.svg", rowRect.X + 8f, rowRect.Y + 8f, 14f, theme.TextSecondary);
            GpuDraw.DrawText(gpu, cache, row.Title, new GpuRect(rowRect.X + 26f, rowRect.Y + 6f, rowRect.Width * 0.55f, 18f),
                theme.TextPrimary, 12f, bold: true);

            row.Values.TryGetValue("status", out var status);
            if (!string.IsNullOrWhiteSpace(status))
            {
                var pill = new GpuRect(rowRect.X + rowRect.Width - 96f, rowRect.Y + 5f, 88f, 20f);
                GpuDraw.FillRoundedRect(gpu, pill, 10f, OptionColor("blue", theme));
                GpuDraw.DrawText(gpu, cache, status, new GpuRect(pill.X + 8f, pill.Y + 2f, 72f, 16f), theme.TextPrimary, 10.5f);
            }

            var docPath = row.DocPath;
            _overlayTargets.Add((rowRect, () => GridRowOpenRequested?.Invoke(docPath)));
            rowY += 34f;
        }

        var newPageRect = new GpuRect(x + 8f, rowY, w - 16f, 28f);
        GpuDraw.DrawText(gpu, cache, "+ New page", new GpuRect(newPageRect.X + 8f, newPageRect.Y + 5f, 120f, 18f), theme.TextMuted, 11.5f);
        _overlayTargets.Add((newPageRect, () =>
        {
            var newPath = Program.ViewModel.Grids.CreateRow(query.Schema.Id, $"Items {query.Rows.Count + 1}");
            InvalidateGridCache();
            GridRowOpenRequested?.Invoke(newPath);
        }));
    }

    private void RenderGalleryGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        GridQueryResult query,
        float x,
        float y,
        float w,
        ThemePalette theme)
    {
        int cols = Math.Max(2, (int)(w / 190f));
        float gap = 10f;
        float cardW = (w - gap * (cols + 1)) / cols;
        float cardH = 96f;

        for (int i = 0; i < query.Rows.Count; i++)
        {
            var row = query.Rows[i];
            int col = i % cols;
            int r = i / cols;
            float cx = x + gap + col * (cardW + gap);
            float cy = y + gap + r * (cardH + gap);
            var cardRect = new GpuRect(cx, cy, cardW, cardH);

            GpuDraw.FillRoundedRect(gpu, cardRect, 7f, cardRect.Contains(_hoverX, _hoverY) ? theme.HoverBackground : theme.SurfaceBackground);
            GpuDraw.DrawRoundedRect(gpu, cardRect, 7f, theme.Border, 1f);
            GpuDraw.FillRoundedRect(gpu, new GpuRect(cx, cy, cardW, 28f), 7f, new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.22f));
            GpuDraw.DrawText(gpu, cache, row.Title, new GpuRect(cx + 10f, cy + 36f, cardW - 20f, 20f),
                theme.TextPrimary, 12.5f, bold: true);

            row.Values.TryGetValue("status", out var status);
            if (!string.IsNullOrWhiteSpace(status))
                GpuDraw.DrawText(gpu, cache, status, new GpuRect(cx + 10f, cy + 62f, cardW - 20f, 16f), theme.TextMuted, 11f);

            var docPath = row.DocPath;
            _overlayTargets.Add((cardRect, () => GridRowOpenRequested?.Invoke(docPath)));
        }
    }

    private void RenderCalendarGridView(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        GridQueryResult query,
        float x,
        float y,
        float w,
        ThemePalette theme)
    {
        var gridId = query.Schema.Id;
        var (calYear, calMonth) = GetCalendarState(gridId);
        var monthStart = new DateTime(calYear, calMonth, 1);
        int daysInMonth = DateTime.DaysInMonth(calYear, calMonth);
        int startDow = (int)monthStart.DayOfWeek;

        GpuDraw.DrawText(gpu, cache, monthStart.ToString("MMMM yyyy", CultureInfo.InvariantCulture),
            new GpuRect(x + 12f, y + 8f, 180f, 20f), theme.TextPrimary, 12.5f, bold: true);

        var prevRect = new GpuRect(x + w - 64f, y + 6f, 24f, 22f);
        var nextRect = new GpuRect(x + w - 34f, y + 6f, 24f, 22f);
        GpuDraw.FillRoundedRect(gpu, prevRect, 4f, theme.HoverBackground);
        GpuDraw.FillRoundedRect(gpu, nextRect, 4f, theme.HoverBackground);
        icons.DrawIcon("ic_fluent_chevron_left_16_regular.svg", prevRect.X + 5f, prevRect.Y + 4f, 14f, theme.TextPrimary);
        icons.DrawIcon("ic_fluent_chevron_right_16_regular.svg", nextRect.X + 5f, nextRect.Y + 4f, 14f, theme.TextPrimary);
        _overlayTargets.Add((prevRect, () =>
        {
            var prev = monthStart.AddMonths(-1);
            SetCalendarState(gridId, prev.Year, prev.Month);
        }));
        _overlayTargets.Add((nextRect, () =>
        {
            var next = monthStart.AddMonths(1);
            SetCalendarState(gridId, next.Year, next.Month);
        }));

        float gridY = y + 34f;
        float cellW = (w - 16f) / 7f;
        float cellH = 42f;
        var datePropId = query.Schema.Properties.FirstOrDefault(p => p.Type == GridPropertyType.Date)?.Id ?? "due";

        for (int day = 1; day <= daysInMonth; day++)
        {
            int slot = startDow + day - 1;
            int col = slot % 7;
            int row = slot / 7;
            var cell = new GpuRect(x + 8f + col * cellW, gridY + row * cellH, cellW - 2f, cellH - 2f);
            GpuDraw.DrawRoundedRect(gpu, cell, 4f, theme.Border, 1f);
            GpuDraw.DrawText(gpu, cache, day.ToString(CultureInfo.InvariantCulture),
                new GpuRect(cell.X + 4f, cell.Y + 2f, 20f, 14f), theme.TextMuted, 10f);

            var dateStr = new DateTime(calYear, calMonth, day).ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
            var hit = query.Rows.FirstOrDefault(r => r.Values.TryGetValue(datePropId, out var d) && d.StartsWith(dateStr, StringComparison.Ordinal));
            if (hit is not null)
            {
                var pill = new GpuRect(cell.X + 3f, cell.Y + 18f, cell.Width - 6f, 18f);
                GpuDraw.FillRoundedRect(gpu, pill, 3f, theme.Accent);
                GpuDraw.DrawText(gpu, cache, hit.Title, new GpuRect(pill.X + 4f, pill.Y + 1f, pill.Width - 6f, 16f),
                    new GpuColor(1f, 1f, 1f, 1f), 10f);
                var docPath = hit.DocPath;
                _overlayTargets.Add((pill, () => GridRowOpenRequested?.Invoke(docPath)));
            }
        }
    }

    private void CycleSelectOption(string docPath, GridPropertyDefinition prop, string currentValue)
    {
        var opts = prop.Options;
        if (opts is null || opts.Count == 0) return;
        int idx = opts.FindIndex(o =>
            string.Equals(o.Id, currentValue, StringComparison.OrdinalIgnoreCase) ||
            string.Equals(o.Name, currentValue, StringComparison.OrdinalIgnoreCase));
        var next = opts[(idx + 1) % opts.Count];
        Program.ViewModel.ApplyGridRowUpdate(docPath, new Dictionary<string, string?> { [prop.Id] = next.Id });
        InvalidateGridCache();
        Program.ViewModel.NotifyGridChanged();
    }

    private float RenderGridRowPropertiesHeader(
        GpuDevice gpu,
        TextLayoutCache cache,
        SvgIconCache icons,
        float x,
        float y,
        float w,
        ThemePalette theme)
    {
        if (_document is null || string.IsNullOrWhiteSpace(_document.GridId))
            return y;

        var dbRec = Program.ViewModel.Grids.GetGrid(_document.GridId);
        if (dbRec is null) return y;

        var schema = dbRec.Schema;
        var props = schema.Properties.Where(p => p.Type != GridPropertyType.Title).ToList();
        float labelW = Math.Min(160f, w * 0.35f);
        float valX = x + labelW + 8f;
        float valW = Math.Max(120f, w - labelW - 16f);

        foreach (var p in props)
        {
            var rowRect = new GpuRect(x, y, w, 28f);
            var lblRect = new GpuRect(x, y, labelW, 28f);
            var valRect = new GpuRect(valX, y, valW, 28f);

            if (lblRect.Contains(_hoverX, _hoverY))
                GpuDraw.FillRoundedRect(gpu, lblRect, 4f, theme.HoverBackground);

            icons.DrawIcon(PropertyTypeIcon(p.Type), lblRect.X + 6f, lblRect.Y + 7f, 14f, theme.TextSecondary);
            GpuDraw.DrawText(gpu, cache, p.Name, new GpuRect(lblRect.X + 26f, lblRect.Y + 6f, lblRect.Width - 32f, 16f),
                theme.TextSecondary, 12f);

            var capturedProp = p;
            _overlayTargets.Add((lblRect, () =>
            {
                _editingRowPropId = null;
                _gridAddPropOpen = false;
                _gridPropEditorOpen = true;
                _gridPopoverGridId = schema.Id;
                _gridPopoverPropId = capturedProp.Id;
                _gridPropNameInput = capturedProp.Name;
                _gridPropFormulaInput = capturedProp.Formula ?? string.Empty;
                _gridPropAiInput = capturedProp.AiAutofillPrompt ?? string.Empty;
                _gridPropField = 0;
                _gridPopoverAnchor = lblRect;
            }));

            _document.PageProperties.TryGetValue(p.Id, out var curVal);
            curVal ??= string.Empty;

            if (_editingRowPropId == p.Id)
            {
                GpuDraw.FillRoundedRect(gpu, valRect, 4f, theme.SurfaceBackground);
                GpuDraw.DrawRoundedRect(gpu, valRect, 4f, theme.Accent, 1.25f);
                GpuDraw.DrawText(gpu, cache, _editingRowPropText.Length > 0 ? _editingRowPropText : "Type value…",
                    new GpuRect(valRect.X + 8f, valRect.Y + 6f, valRect.Width - 14f, 16f),
                    _editingRowPropText.Length > 0 ? theme.TextPrimary : theme.TextMuted, 12f);
            }
            else if (p.Type == GridPropertyType.Checkbox)
            {
                bool isChecked = string.Equals(curVal, "true", StringComparison.OrdinalIgnoreCase);
                icons.DrawIcon(
                    isChecked ? "ic_fluent_checkbox_checked_16_regular.svg" : "ic_fluent_checkbox_unchecked_16_regular.svg",
                    valRect.X + 6f, valRect.Y + 6f, 16f, isChecked ? theme.Accent : theme.TextMuted);
                _overlayTargets.Add((valRect, () =>
                {
                    var next = isChecked ? "false" : "true";
                    if (_document.DocumentPath is { Length: > 0 } dp)
                        Program.ViewModel.ApplyGridRowUpdate(dp, new Dictionary<string, string?> { [capturedProp.Id] = next });
                    InvalidateGridCache();
                    Program.ViewModel.NotifyGridChanged();
                }));
            }
            else if (p.Type is GridPropertyType.Status or GridPropertyType.Select)
            {
                if (valRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, valRect, 4f, theme.HoverBackground);
                if (curVal.Length > 0)
                {
                    var opt = p.Options?.FirstOrDefault(o =>
                        string.Equals(o.Id, curVal, StringComparison.OrdinalIgnoreCase) ||
                        string.Equals(o.Name, curVal, StringComparison.OrdinalIgnoreCase));
                    var label = opt?.Name ?? curVal;
                    var pill = new GpuRect(valRect.X + 6f, valRect.Y + 3f, Math.Min(valRect.Width - 12f, Math.Max(48f, label.Length * 7.2f + 18f)), 22f);
                    GpuDraw.FillRoundedRect(gpu, pill, 11f, OptionColor(opt?.Color ?? "gray", theme));
                    GpuDraw.DrawText(gpu, cache, label, new GpuRect(pill.X + 8f, pill.Y + 3f, pill.Width - 12f, 16f), theme.TextPrimary, 11f);
                }
                else
                {
                    GpuDraw.DrawText(gpu, cache, "Empty", new GpuRect(valRect.X + 6f, valRect.Y + 6f, valRect.Width - 12f, 16f), theme.TextMuted, 12f);
                }

                var docPath = _document.DocumentPath ?? string.Empty;
                var valCopy = curVal;
                _overlayTargets.Add((valRect, () =>
                {
                    if (docPath.Length > 0) CycleSelectOption(docPath, capturedProp, valCopy);
                }));
            }
            else
            {
                if (valRect.Contains(_hoverX, _hoverY))
                    GpuDraw.FillRoundedRect(gpu, valRect, 4f, theme.HoverBackground);
                var display = p.Type == GridPropertyType.MultiSelect
                    ? string.Join(", ", GridService.ParseStringArray(curVal))
                    : curVal;
                GpuDraw.DrawText(gpu, cache, display.Length > 0 ? display : "Empty",
                    new GpuRect(valRect.X + 6f, valRect.Y + 6f, valRect.Width - 12f, 16f),
                    display.Length > 0 ? theme.TextPrimary : theme.TextMuted, 12f);

                var valCopy = curVal;
                _overlayTargets.Add((valRect, () =>
                {
                    _gridAddPropOpen = false;
                    _gridPropEditorOpen = false;
                    _editingRowPropId = capturedProp.Id;
                    _editingRowPropText = valCopy;
                }));
            }

            y += 30f;
        }

        // "+ Add a property" button (matching Notion row page)
        y += 4f;
        var addBtnRect = new GpuRect(x, y, 134f, 28f);
        GpuDraw.FillRoundedRect(gpu, addBtnRect, 6f, addBtnRect.Contains(_hoverX, _hoverY) ? theme.HoverBackground : new GpuColor(theme.HoverBackground.R, theme.HoverBackground.G, theme.HoverBackground.B, 0.45f));
        GpuDraw.DrawText(gpu, cache, "+ Add a property", new GpuRect(addBtnRect.X + 10f, addBtnRect.Y + 6f, 118f, 16f),
            theme.TextSecondary, 12f);
        _overlayTargets.Add((addBtnRect, () =>
        {
            _editingRowPropId = null;
            _gridPropEditorOpen = false;
            _gridAddPropOpen = true;
            _gridPopoverGridId = schema.Id;
            _gridPopoverPropId = string.Empty;
            _gridPropNameInput = string.Empty;
            _gridPopoverAnchor = addBtnRect;
        }));

        y += 38f;
        GpuDraw.DrawLine(gpu, x, y, x + w, y, theme.Border, 1f);
        return y + 14f;
    }

    private static string PropertyTypeIcon(GridPropertyType type) => type switch
    {
        GridPropertyType.Title => "ic_fluent_document_16_regular.svg",
        GridPropertyType.Date or GridPropertyType.CreatedTime or GridPropertyType.LastEditedTime => "ic_fluent_calendar_16_regular.svg",
        GridPropertyType.Status => "ic_fluent_status_16_regular.svg",
        GridPropertyType.Select => "ic_fluent_chevron_circle_down_16_regular.svg",
        GridPropertyType.MultiSelect => "ic_fluent_list_16_regular.svg",
        GridPropertyType.Checkbox => "ic_fluent_checkbox_checked_16_regular.svg",
        GridPropertyType.Number => "ic_fluent_number_symbol_16_regular.svg",
        GridPropertyType.Url => "ic_fluent_link_16_regular.svg",
        GridPropertyType.Email => "ic_fluent_mail_16_regular.svg",
        GridPropertyType.Phone => "ic_fluent_call_16_regular.svg",
        GridPropertyType.Files => "ic_fluent_attach_16_regular.svg",
        GridPropertyType.Relation => "ic_fluent_flow_16_regular.svg",
        GridPropertyType.Rollup => "ic_fluent_search_16_regular.svg",
        GridPropertyType.Formula => "ic_fluent_math_formula_16_regular.svg",
        _ => "ic_fluent_align_left_16_regular.svg"
    };

    private static List<GridPropertyDefinition> ResolveVisibleProperties(GridSchema schema, GridViewDefinition view)
    {
        if (view.VisiblePropertyIds.Count == 0) return schema.Properties;
        var list = new List<GridPropertyDefinition>();
        foreach (var id in view.VisiblePropertyIds)
            if (schema.FindProperty(id) is { } p)
                list.Add(p);
        return list.Count > 0 ? list : schema.Properties;
    }

    private static float MeasureBoardHeight(GridQueryResult query)
    {
        int maxRows = query.Groups.Count > 0 ? query.Groups.Max(g => g.Rows.Count) : 1;
        return Math.Max(130f, 54f + maxRows * 60f);
    }

    private static float MeasureGalleryHeight(GridQueryResult query, float w)
    {
        int cols = Math.Max(2, (int)(w / 190f));
        int rows = Math.Max(1, (int)Math.Ceiling(query.Rows.Count / (double)cols));
        return Math.Max(120f, rows * 106f + 16f);
    }

    private static GpuColor OptionColor(string color, ThemePalette theme) => color.ToLowerInvariant() switch
    {
        "green" => new GpuColor(0.18f, 0.58f, 0.36f, 0.45f),
        "blue" => new GpuColor(0.20f, 0.48f, 0.85f, 0.45f),
        "purple" => new GpuColor(0.56f, 0.34f, 0.84f, 0.45f),
        "amber" or "yellow" => new GpuColor(0.82f, 0.58f, 0.14f, 0.45f),
        "red" => new GpuColor(0.82f, 0.24f, 0.28f, 0.45f),
        _ => theme.HoverBackground
    };
}
