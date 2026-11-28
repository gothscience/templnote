using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Animation;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Text;
using Microsoft.UI.Xaml.Navigation;
using Windows.Foundation;
using Windows.UI;
using Windows.UI.Core;
using Windows.UI.Text;
using Windows.UI.ViewManagement;
using Templnote.App.ViewModels;
using Templnote.Core;
using Templnote.Engine;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Pickers;
using Windows.System;
using VirtualKey = Windows.System.VirtualKey;

namespace Templnote.App.Views;

public sealed partial class EditorSurfaceControl : UserControl
{
    private string _selectionBlockId = string.Empty;
    private int _selectionStart;
    private int _selectionEnd;
    private int _focusRetries;
    private bool _settingBlockType;
    private bool _textSyncQueued;
    private bool _toolbarVisible;
    private Storyboard? _toolbarStoryboard;
    private Storyboard? _toolbarMoveStoryboard;
    private Storyboard? _highlightStoryboard;
    private ScrollMode _savedToolbarScrollMode = ScrollMode.Auto;
    private readonly Dictionary<string, SvgImageSource> _alignIcons = new(StringComparer.Ordinal);

    // One shared motion profile for the text, selection and toolbar slides.
    private static readonly TimeSpan SlideSpan = TimeSpan.FromMilliseconds(160);

    /// <summary>Honour the OS "show animations" accessibility setting. All
    /// motion in the editor goes through here so the preview stays minimal
    /// for users who ask for less movement.</summary>
    private static readonly UISettings UiSettings = new();

    private static bool AnimationsEnabled
    {
        get
        {
            try { return UiSettings.AnimationsEnabled; }
            catch { return true; }
        }
    }

    private static Duration Motion(TimeSpan span) => new(AnimationsEnabled ? span : TimeSpan.Zero);
    private static CubicEase SlideEase() => new() { EasingMode = EasingMode.EaseOut };
    private readonly Dictionary<string, (string Text, bool AutoFormat)> _pendingText = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> _lastDisplay = new(StringComparer.Ordinal);

    // Selection restored after a toolbar command, so applying two formats in a
    // row does not require selecting the text twice.
    private bool _restoreSelection;
    private int _restoreStart;
    private int _restoreLength;

    private DispatcherTimer? _holdTimer;
    private DispatcherTimer? _autoScrollTimer;
    private bool _dragging;
    private string _dragId = string.Empty;
    private int _sourceIndex = -1;
    private int _targetIndex = -2;
    private double _dragHeight;
    private double _pointerStartY;
    private double _pointerY;
    private bool _dropTargetComputed;
    private uint _dragPointerId;
    private Microsoft.UI.Xaml.Input.Pointer? _dragPointer;
    private UIElement? _gripElement;
    private string _dragParent = string.Empty;
    private int _dragDestination;

    private DocumentSessionViewModel? _document;
    public DocumentSessionViewModel ViewModel => _document ??= new DocumentSessionViewModel();

    public event Action? SurfaceActivated;

    public EditorSurfaceControl()
    {
        InitializeComponent();
        InitialiseCommandMenu();
        LinkSuggestionList.ItemsSource = _linkOptions;
        Loaded += OnSurfaceLoaded;
        Unloaded += OnSurfaceUnloaded;
        PointerPressed += (_, _) => SurfaceActivated?.Invoke();
        GotFocus += (_, _) => SurfaceActivated?.Invoke();
        UpdateDebugMode();
        UpdateToolbarBackground();
        _ = LoadAlignIconsAsync();
    }

    public void SetDocument(DocumentSessionViewModel? document)
    {
        if (ReferenceEquals(_document, document)) return;
        if (_document is not null)
        {
            EnsureTextSynced();
            _document.BeforeSave -= EnsureTextSynced;
            _document.PropertyChanged -= OnViewModelPropertyChanged;
        }
        _document = document;
        _pendingText.Clear();
        _lastDisplay.Clear();
        CloseCommandMenu(restoreFocus: false);
        HideToolbar();

        DataContext = _document;
        BlocksList.ItemsSource = _document?.Blocks;
        if (_document is not null)
        {
            _document.BeforeSave += EnsureTextSynced;
            _document.PropertyChanged += OnViewModelPropertyChanged;
            UpdatePaperWidth();
        }
    }

    private bool _debugMode;
    private bool _debugModeSet;

    private void OnPreferencesChangedDebug()
    {
        UpdateDebugMode();
        UpdateToolbarBackground();
        _ = LoadAlignIconsAsync();
    }

    private void OnEditorActualThemeChanged(FrameworkElement sender, object args)
    {
        UpdateToolbarBackground();
        _ = LoadAlignIconsAsync();
    }

    /// <summary>Tint the acrylic from the app's themed card colour so it
    /// follows light/dark mode instead of the always-dark palette Surface.</summary>
    private void UpdateToolbarBackground()
    {
        var color = Application.Current.Resources.TryGetValue("CardBackgroundFillColorDefaultBrush", out var value)
            && value is SolidColorBrush card
                ? Windows.UI.Color.FromArgb(255, card.Color.R, card.Color.G, card.Color.B)
                : (Application.Current.RequestedTheme == ApplicationTheme.Light
                    ? Windows.UI.Color.FromArgb(255, 0xF3, 0xF3, 0xF3)
                    : Windows.UI.Color.FromArgb(255, 0x32, 0x32, 0x32));
        SelectionToolbarAcrylic.TintColor = color;
        SelectionToolbarAcrylic.FallbackColor = color;
    }

    private static Color SystemForegroundColor()
        => Application.Current.Resources.TryGetValue("TextFillColorPrimary", out var value) && value is Color color
            ? color
            : (Application.Current.RequestedTheme == ApplicationTheme.Light
                ? Microsoft.UI.Colors.Black : Microsoft.UI.Colors.White);

    private static Color SystemAccentColor()
    {
        foreach (var key in new[] { "AccentColor", "SystemAccentColor" })
            if (Application.Current.Resources.TryGetValue(key, out var value) && value is Color color)
                return color;
        if (Application.Current.Resources.TryGetValue("AccentFillColorDefaultBrush", out var brush)
            && brush is SolidColorBrush accent) return accent.Color;
        return Microsoft.UI.Colors.Blue;
    }

    /// <summary>Load an SVG and replace its hardcoded fill with a system colour.</summary>
    private static async Task<SvgImageSource?> LoadThemedSvgAsync(string file, Color color)
    {
        try
        {
            var path = Path.Combine(AppContext.BaseDirectory, "Assets", file);
            if (!File.Exists(path)) return null;
            var svg = await File.ReadAllTextAsync(path);
            svg = svg.Replace("#212121", $"#{color.R:X2}{color.G:X2}{color.B:X2}", StringComparison.Ordinal);
            using var stream = new MemoryStream(Encoding.UTF8.GetBytes(svg));
            var source = new SvgImageSource { RasterizePixelWidth = 16, RasterizePixelHeight = 16 };
            await source.SetSourceAsync(stream.AsRandomAccessStream());
            return source;
        }
        catch
        {
            return null;
        }
    }

    private async Task LoadAlignIconsAsync()
    {
        var foreground = SystemForegroundColor();
        var accent = SystemAccentColor();
        var files = new (string Key, string File)[]
        {
            ("left", "ic_fluent_align_left_16_regular.svg"),
            ("center", "ic_fluent_align_center_vertical_16_regular.svg"),
            ("right", "ic_fluent_align_right_16_regular.svg")
        };
        foreach (var (key, file) in files)
        {
            var normal = await LoadThemedSvgAsync(file, foreground);
            var active = await LoadThemedSvgAsync(file, accent);
            if (normal is not null) _alignIcons[key + ":normal"] = normal;
            if (active is not null) _alignIcons[key + ":active"] = active;
        }
        UpdateAlignIcons();
    }

    /// <summary>Use the accent variant for the alignment that is active.</summary>
    private void UpdateAlignIcons()
    {
        if (SelectionToolbar.DataContext is not BlockViewModel block) return;
        void Set(string key, Image image, bool active)
        {
            if (_alignIcons.TryGetValue(key + (active ? ":active" : ":normal"), out var source))
                image.Source = source;
        }
        Set("left", AlignLeftIcon, block.Align == "left");
        Set("center", AlignCenterIcon, block.Align == "center");
        Set("right", AlignRightIcon, block.Align == "right");
    }

    /// <summary>Debug mode realizes every block in the document, including
    /// off-screen ones, so each can show its border and measured height.</summary>
    private void UpdateDebugMode()
    {
        var debug = Preferences.Instance.ShowBlockDebugBorders;
        if (_debugModeSet && debug == _debugMode) return;
        _debugModeSet = true;
        _debugMode = debug;
        var key = debug ? "AllBlocks" : "VirtualizedBlocks";
        if (Resources.TryGetValue(key, out var value) && value is ItemsPanelTemplate template)
            BlocksList.ItemsPanel = template;
        // Rebind so every container is created with the new panel; changing
        // ItemsPanel alone leaves already-realized items stranded.
        BlocksList.ItemsSource = null;
        BlocksList.ItemsSource = _document?.Blocks;
        BlocksList.UpdateLayout();
    }

    private void OnSurfaceLoaded(object sender, RoutedEventArgs e)
    {
        Preferences.Instance.Changed += OnPreferencesChangedDebug;
        ActualThemeChanged += OnEditorActualThemeChanged;
        if (_document is not null)
        {
            _document.BeforeSave -= EnsureTextSynced;
            _document.BeforeSave += EnsureTextSynced;
        }
        UpdatePaperWidth();
    }

    private void OnSurfaceUnloaded(object sender, RoutedEventArgs e)
    {
        if (_document is not null)
            _document.BeforeSave -= EnsureTextSynced;
        CloseCommandMenu(restoreFocus: false);
        HideToolbar();
        Preferences.Instance.Changed -= OnPreferencesChangedDebug;
        ActualThemeChanged -= OnEditorActualThemeChanged;
        _holdTimer?.Stop();
        _autoScrollTimer?.Stop();
    }

    private void OnViewModelPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(DocumentSessionViewModel.EditorWidth)) UpdatePaperWidth();
    }

    private void OnScrollSizeChanged(object sender, SizeChangedEventArgs e) => UpdatePaperWidth();

    private void UpdatePaperWidth()
    {
        var available = EditorScroll.ActualWidth;
        if (available <= 0) return;
        var width = Math.Min(ViewModel.EditorWidth, Math.Max(320, available - 32));
        PaperBorder.Width = width;
        PaperBorder.MaxWidth = width;
    }

    /// <summary>WinUI represents a soft break as CR (or CRLF). Keep it as LF
    /// in the engine; stripping CR silently deleted every multiline break.</summary>
    private static string NormalizeText(string value)
        => value.Replace("\r\n", "\n", StringComparison.Ordinal)
                .Replace("\r", "\n", StringComparison.Ordinal);

    private bool _settingDisplay;
    private bool _applyingReveal;

    /// <summary>Rebuild the rendered layer from the current inline model, so
    /// the caret's span shows muted syntax while everything else is rendered.</summary>
    private void RefreshRendered(TextBox box)
    {
        if (box.DataContext is not BlockViewModel block) return;
        var parent = VisualTreeHelper.GetParent(box) as FrameworkElement;
        var rendered = parent is null ? null : FindNamed(parent, "RenderedText") as TextBlock;
        if (rendered is not null) RefreshRendered(rendered, block);
    }

    private void RefreshRendered(TextBlock rendered, BlockViewModel block)
    {
        rendered.Inlines.Clear();
        var text = block.DisplayText;
        var pos = 0;
        foreach (var run in block.Inline.Runs.OrderBy(r => r.Start))
        {
            if (run.Start > pos) rendered.Inlines.Add(new Run { Text = text[pos..run.Start] });
            var end = Math.Min(run.Start + run.Length, text.Length);
            if (end > run.Start)
            {
                var element = new Run { Text = text[run.Start..end] };
                if (run.IsSyntax)
                    element.Foreground = Application.Current.Resources.TryGetValue("Templnote.SyntaxMuted", out var brush)
                        && brush is Brush muted ? muted : element.Foreground;
                else ApplyRunFormat(element, run.Format);
                rendered.Inlines.Add(element);
            }
            pos = end;
        }
        if (pos < text.Length) rendered.Inlines.Add(new Run { Text = text[pos..] });
    }

    private static void ApplyRunFormat(Run run, string? format)
    {
        switch (format)
        {
            case "bold": run.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold; break;
            case "italic": run.FontStyle = FontStyle.Italic; break;
            case "underline": run.TextDecorations = TextDecorations.Underline; break;
            case "strike": run.TextDecorations = TextDecorations.Strikethrough; break;
            case "code":
                run.FontFamily = new FontFamily(Preferences.Instance.ResolveCodeFont());
                run.FontSize = Math.Max(11, run.FontSize - 1);
                break;
            case "link":
                run.Foreground = Application.Current.Resources.TryGetValue("Templnote.AccentBrush", out var accent)
                    && accent is Brush accentBrush ? accentBrush : run.Foreground;
                run.TextDecorations = TextDecorations.Underline;
                break;
            case "image":
                run.FontStyle = FontStyle.Italic;
                run.Foreground = Application.Current.Resources.TryGetValue("TextFillColorSecondaryBrush", out var muted)
                    && muted is Brush mutedBrush ? mutedBrush : run.Foreground;
                break;
            case "subscript":
            case "superscript":
                run.FontSize = Math.Max(9, run.FontSize - 3);
                // Typography.Variants keeps the glyph on the correct baseline
                // without changing the underlying markdown text.
                Typography.SetVariants(run, format == "subscript"
                    ? FontVariants.Subscript : FontVariants.Superscript);
                break;
        }
    }

    /// <summary>Reveal only the span the caret is in, keeping the caret at the
    /// same raw offset while the display text grows or shrinks.</summary>
    private void ApplyReveal(TextBox box, int spanIndex)
    {
        if (box.DataContext is not BlockViewModel block || _applyingReveal) return;
        var rawStart = block.Inline.ToRaw(box.SelectionStart);
        var rawEnd = block.Inline.ToRaw(box.SelectionStart + box.SelectionLength);
        if (spanIndex >= 0 && spanIndex < block.Inline.Spans.Count)
        {
            var s = block.Inline.Spans[spanIndex];
            if (rawStart == s.RawStart && rawEnd == s.RawEnd - s.CloseLength)
                rawEnd = s.RawEnd;
        }
        _applyingReveal = true;
        block.SetRevealedSpan(spanIndex);
        var displayStart = Math.Clamp(block.Inline.ToDisplay(rawStart), 0, box.Text.Length);
        var displayEnd = Math.Clamp(block.Inline.ToDisplay(rawEnd), displayStart, box.Text.Length);
        _settingDisplay = true;
        if (box.Text != block.DisplayText) box.Text = block.DisplayText;
        // Setting SelectionStart alone collapses a selection. Restore the whole
        // range so the selection toolbar survives the reveal/alignment update.
        box.Select(displayStart, displayEnd - displayStart);
        _lastDisplay[block.Id] = box.Text;
        RefreshRendered(box);
        UpdateCaret(box);
        _settingDisplay = false;
        _applyingReveal = false;
    }

    private readonly Dictionary<TextBlock, PropertyChangedEventHandler> _renderedHooks = new();

    // One reused probe per UI thread: allocating a TextBlock on every
    // SelectionChanged was the main source of layout churn while typing.
    [ThreadStatic] private static TextBlock? _measureProbe;

    private static double MeasureText(string text, BlockViewModel block)
    {
        var probe = _measureProbe ??= new TextBlock
        {
            TextWrapping = TextWrapping.NoWrap,
            Padding = new Thickness(0)
        };
        probe.Text = text;
        probe.FontFamily = block.FontFamily;
        probe.FontSize = block.FontSize;
        probe.FontWeight = block.FontWeight;
        probe.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
        return probe.DesiredSize.Width;
    }

    private readonly record struct CaretPoint(double X, double Y, double LineHeight);

    private static double AlignmentOffsetFor(string line, BlockViewModel block, double width)
        => block.Align switch
        {
            "center" => Math.Max(0, (width - MeasureText(line, block)) / 2),
            "right" => Math.Max(0, width - MeasureText(line, block)),
            _ => 0
        };

    /// <summary>Greedy word wrap matching the TextBlock's wrapping closely
    /// enough to place the drawn caret on soft-wrapped lines as well as on
    /// explicit line breaks.</summary>
    private string? _wrapText;
    private double _wrapWidth;
    private double _wrapFontSize;
    private string _wrapFontChoice = string.Empty;
    private List<(int Start, string Text)>? _wrapLines;

    private List<(int Start, string Text)> WrapLines(string display, BlockViewModel block, double maxWidth)
    {
        var choice = Preferences.Instance.FontFamily + "|" + block.Type;
        if (_wrapLines is not null && ReferenceEquals(_wrapText, display)
            && Math.Abs(_wrapWidth - maxWidth) < 0.5 && _wrapFontSize == block.FontSize
            && _wrapFontChoice == choice) return _wrapLines;

        var lines = new List<(int, string)>();
        var pos = 0;
        while (true)
        {
            var newline = display.IndexOf('\n', pos);
            var logicalEnd = newline < 0 ? display.Length : newline;
            var text = display[pos..logicalEnd];
            var offset = 0;
            if (text.Length == 0) lines.Add((pos, string.Empty));
            while (offset < text.Length)
            {
                var remaining = text[offset..];
                var fit = FitPrefix(remaining, block, maxWidth);
                lines.Add((pos + offset, remaining[..fit]));
                offset += fit;
                if (offset < text.Length && text[offset] == ' ') ++offset;
            }
            if (newline < 0) break;
            pos = newline + 1;
        }
        _wrapText = display;
        _wrapWidth = maxWidth;
        _wrapFontSize = block.FontSize;
        _wrapFontChoice = choice;
        _wrapLines = lines;
        return lines;
    }

    private static int FitPrefix(string text, BlockViewModel block, double maxWidth)
    {
        var lo = 1;
        var hi = text.Length;
        while (lo < hi)
        {
            var mid = (lo + hi + 1) / 2;
            if (MeasureText(text[..mid], block) <= maxWidth) lo = mid;
            else hi = mid - 1;
        }
        return lo;
    }

    /// <summary>Caret position relative to the block's text box, including
    /// soft-wrap Y and alignment X.</summary>
    private CaretPoint CaretAt(TextBox box, BlockViewModel block, int displayCaret)
    {
        var position = Math.Clamp(displayCaret, 0, block.DisplayText.Length);
        var width = Math.Max(40, box.ActualWidth);
        var lineHeight = Math.Max(18, block.FirstLineHeight - 8);
        var lines = WrapLines(block.DisplayText, block, width);
        var top = 4.0;
        for (var i = 0; i < lines.Count; ++i)
        {
            var (start, line) = lines[i];
            var end = start + line.Length;
            if (position <= end || i == lines.Count - 1)
            {
                var prefix = block.DisplayText[start..Math.Clamp(position, start, end)];
                var x = AlignmentOffsetFor(line, block, width) + MeasureText(prefix, block);
                return new(x, top, lineHeight);
            }
            top += lineHeight;
        }
        return new(0, top, lineHeight);
    }

    private void UpdateCaret(TextBox box)
    {
        if (box.DataContext is not BlockViewModel block) return;
        var parent = VisualTreeHelper.GetParent(box) as FrameworkElement;
        if (parent is null) return;
        var caret = FindNamed(parent, "CaretIndicator") as Border;
        var selection = FindNamed(parent, "SelectionHighlight") as Border;
        if (!block.IsFocused)
        {
            if (caret is not null) caret.Visibility = Visibility.Collapsed;
            if (selection is not null) selection.Visibility = Visibility.Collapsed;
            return;
        }
        var display = block.DisplayText;
        var start = Math.Clamp(box.SelectionStart, 0, display.Length);
        var end = Math.Clamp(start + box.SelectionLength, start, display.Length);
        var point = CaretAt(box, block, start);
        var height = Math.Max(14, block.FontSize * 1.1);
        var top = point.Y + (point.LineHeight - height) / 2;
        var x = point.X;
        if (box.SelectionLength > 0)
        {
            if (caret is not null) caret.Visibility = Visibility.Collapsed;
            if (selection is not null)
            {
                var wasVisible = selection.Visibility == Visibility.Visible;
                // On a wrapped selection the highlight covers the last visual
                // line, which starts at the text box's left margin.
                var endPoint = CaretAt(box, block, end);
                var width = Math.Max(1, endPoint.Y == point.Y ? endPoint.X - x : Math.Max(endPoint.X, box.ActualWidth - x));
                selection.Height = height;
                selection.Visibility = Visibility.Visible;
                var highlightTransform = selection.RenderTransform as TranslateTransform
                    ?? new TranslateTransform();
                if (!ReferenceEquals(selection.RenderTransform, highlightTransform))
                    selection.RenderTransform = highlightTransform;
                MoveSelectionHighlight(selection, highlightTransform, x, top, width, animate: wasVisible);
            }
            return;
        }
        if (selection is not null) selection.Visibility = Visibility.Collapsed;
        if (caret is not null)
        {
            caret.Height = height;
            caret.Margin = new Thickness(x, top, 0, 0);
            caret.Visibility = Visibility.Visible;
        }
    }

    private void OnRenderedLoaded(object sender, RoutedEventArgs e)
    {
        if (sender is not TextBlock rendered || rendered.DataContext is not BlockViewModel block) return;
        RefreshRendered(rendered, block);
        if (_renderedHooks.ContainsKey(rendered)) return;
        PropertyChangedEventHandler handler = (_, args) =>
        {
            if (args.PropertyName is nameof(BlockViewModel.DisplayText) or nameof(BlockViewModel.Inline))
                RefreshRendered(rendered, block);
        };
        block.PropertyChanged += handler;
        _renderedHooks[rendered] = handler;
        // ListView containers are recycled. Release the handler when the
        // visual leaves the tree, otherwise every realized TextBlock stays
        // subscribed forever and the same refresh runs many times.
        rendered.Unloaded += (_, _) =>
        {
            block.PropertyChanged -= handler;
            _renderedHooks.Remove(rendered);
        };
    }

    private void OnTodoToggle(object sender, RoutedEventArgs e)
    {
        if (sender is Button button && button.DataContext is BlockViewModel block)
            ViewModel.SetChecked(block, !block.Checked);
    }

    private void OnSelectionChanged(object sender, RoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not BlockViewModel block) return;
        if (_applyingReveal || _settingDisplay) return;
        var rawStart = block.Inline.ToRaw(box.SelectionStart);
        var rawEnd = block.Inline.ToRaw(box.SelectionStart + box.SelectionLength);
        var span = block.Inline.SpanAtRaw(rawStart);
        if (span != block.RevealedSpanIndex) ApplyReveal(box, span);
        _selectionBlockId = block.Id;
        _selectionStart = Math.Min(rawStart, rawEnd);
        _selectionEnd = Math.Max(rawStart, rawEnd);
        ViewModel.SetSelection(_selectionBlockId, _selectionStart, _selectionEnd);
        if (box.SelectionLength > 0) ShowToolbar(box, block);
        else HideToolbar();
        UpdateCaret(box);
    }

    /// <summary>The toolbar is selection-only: focus alone never shows it.</summary>
    private void ShowToolbar(TextBox box, BlockViewModel block)
    {
        var firstShow = !_toolbarVisible;
        SelectionToolbar.DataContext = block;
        UpdateBlockTypeSelection(block);
        UpdateToolbarStates(block);
        if (firstShow)
        {
            _toolbarVisible = true;
            _savedToolbarScrollMode = EditorScroll.VerticalScrollMode;
            EditorScroll.VerticalScrollMode = ScrollMode.Disabled;
            SelectionToolbar.Visibility = Visibility.Visible;
            PlaceSelectionToolbar(box, animate: false);
            AnimateToolbar(show: true);
            return;
        }

        // A hide animation may still be running from a transient focus change.
        // Cancel it by re-running the show animation before following the caret.
        if (SelectionToolbar.Visibility != Visibility.Visible || SelectionToolbar.Opacity < 0.99)
        {
            SelectionToolbar.Visibility = Visibility.Visible;
            AnimateToolbar(show: true);
        }
        PlaceSelectionToolbar(box, animate: true);
    }

    private void HideToolbar()
    {
        if (!_toolbarVisible) return;
        _toolbarVisible = false;
        EditorScroll.VerticalScrollMode = _savedToolbarScrollMode;
        AnimateToolbar(show: false);
    }

    private void AnimateToolbar(bool show)
    {
        _toolbarStoryboard?.Stop();
        var duration = Motion(TimeSpan.FromMilliseconds(180));
        var ease = new CubicEase
        {
            EasingMode = show ? EasingMode.EaseOut : EasingMode.EaseIn
        };
        var opacity = new DoubleAnimation
        {
            To = show ? 1 : 0, Duration = duration, EasingFunction = ease
        };
        var slide = new DoubleAnimation
        {
            To = show ? 0 : 6, Duration = duration, EasingFunction = ease,
            EnableDependentAnimation = true
        };
        Storyboard.SetTarget(opacity, SelectionToolbar);
        Storyboard.SetTargetProperty(opacity, "Opacity");
        Storyboard.SetTarget(slide, SelectionToolbarTransform);
        Storyboard.SetTargetProperty(slide, "Y");
        var storyboard = new Storyboard();
        storyboard.Children.Add(opacity);
        storyboard.Children.Add(slide);
        storyboard.Completed += (_, _) =>
        {
            if (!_toolbarVisible) SelectionToolbar.Visibility = Visibility.Collapsed;
            _toolbarStoryboard = null;
        };
        _toolbarStoryboard = storyboard;
        storyboard.Begin();
    }

    /// <summary>Place the toolbar above or below the end of the selection,
    /// depending on which side has room in the editor viewport.</summary>
    private void PlaceSelectionToolbar(TextBox box, bool animate)
    {
        if (box.DataContext is not BlockViewModel block) return;
        var display = block.DisplayText;
        var caret = Math.Clamp(box.SelectionStart + box.SelectionLength, 0, display.Length);
        var point = CaretAt(box, block, caret);
        var anchor = box.TransformToVisual(EditorRoot)
            .TransformBounds(new Rect(point.X, point.Y, 1, point.LineHeight));
        // The block text may be mid-slide after an alignment change. Its render
        // transform is part of the visual transform above, so remove it to get
        // the final (unshifted) position the toolbar should slide toward.
        var textShift = (box.RenderTransform as TranslateTransform)?.X ?? 0;
        anchor = new Rect(anchor.Left - textShift, anchor.Top, anchor.Width, anchor.Height);

        SelectionToolbar.Visibility = Visibility.Visible;
        SelectionToolbar.UpdateLayout();
        var height = SelectionToolbar.ActualHeight;
        var width = SelectionToolbar.ActualWidth;
        var gap = 8;
        var below = EditorRoot.ActualHeight - anchor.Bottom - gap;
        var above = anchor.Top - gap;
        double top;
        if (below >= height) top = anchor.Bottom + gap;
        else if (above >= height) top = anchor.Top - height - gap;
        else top = below >= above ? anchor.Bottom + gap : anchor.Top - height - gap;
        top = Math.Clamp(top, 8, Math.Max(8, EditorRoot.ActualHeight - height - 8));

        // Keep the toolbar over the paper, not the whole window: on wide
        // screens the editor area is much larger than the note itself.
        var paper = PaperBorder.TransformToVisual(EditorRoot)
            .TransformBounds(new Rect(0, 0, PaperBorder.ActualWidth, PaperBorder.ActualHeight));
        var minLeft = paper.Left + 8;
        var maxLeft = paper.Right - width - 8;
        if (maxLeft < minLeft)
        {
            minLeft = 8;
            maxLeft = Math.Max(8, EditorRoot.ActualWidth - width - 8);
        }
        var left = Math.Clamp(anchor.Left - width / 2, minLeft, maxLeft);
        MoveToolbar(left, top, animate);
    }

    /// <summary>Slide the text's selection highlight to its new position and size.</summary>
    private void MoveSelectionHighlight(Border selection, TranslateTransform? transform,
        double x, double y, double width, bool animate)
    {
        _highlightStoryboard?.Stop();
        if (!animate || transform is null)
        {
            selection.Margin = new Thickness(x, y, 0, 0);
            if (transform is not null) { transform.X = 0; transform.Y = 0; }
            selection.Width = width;
            return;
        }
        // Carry the current Margin offset into the transform before clearing
        // it, otherwise the highlight jumps to 0 before sliding.
        if (selection.Margin.Left != 0 || selection.Margin.Top != 0)
        {
            transform.X = selection.Margin.Left;
            transform.Y = selection.Margin.Top;
            selection.Margin = new Thickness(0, 0, 0, 0);
        }
        var duration = Motion(SlideSpan);
        var ease = SlideEase();
        var moveX = new DoubleAnimation { To = x, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true };
        var moveY = new DoubleAnimation { To = y, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true };
        var resize = new DoubleAnimation { To = width, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true };
        Storyboard.SetTarget(moveX, transform);
        Storyboard.SetTargetProperty(moveX, "X");
        Storyboard.SetTarget(moveY, transform);
        Storyboard.SetTargetProperty(moveY, "Y");
        Storyboard.SetTarget(resize, selection);
        Storyboard.SetTargetProperty(resize, "Width");
        var storyboard = new Storyboard();
        storyboard.Children.Add(moveX);
        storyboard.Children.Add(moveY);
        storyboard.Children.Add(resize);
        storyboard.Completed += (_, _) => _highlightStoryboard = null;
        _highlightStoryboard = storyboard;
        storyboard.Begin();
    }

    /// <summary>Slide the floating toolbar to its new position.</summary>
    private void MoveToolbar(double x, double y, bool animate)
    {
        _toolbarMoveStoryboard?.Stop();
        if (!animate)
        {
            SelectionToolbarPosition.X = x;
            SelectionToolbarPosition.Y = y;
            return;
        }
        var duration = Motion(SlideSpan);
        var ease = SlideEase();
        var moveX = new DoubleAnimation
        {
            To = x, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true
        };
        var moveY = new DoubleAnimation
        {
            To = y, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true
        };
        Storyboard.SetTarget(moveX, SelectionToolbarPosition);
        Storyboard.SetTargetProperty(moveX, "X");
        Storyboard.SetTarget(moveY, SelectionToolbarPosition);
        Storyboard.SetTargetProperty(moveY, "Y");
        var storyboard = new Storyboard();
        storyboard.Children.Add(moveX);
        storyboard.Children.Add(moveY);
        storyboard.Completed += (_, _) => _toolbarMoveStoryboard = null;
        _toolbarMoveStoryboard = storyboard;
        storyboard.Begin();
    }

    /// <summary>Light up every format that covers the selected range, and show
    /// the selection size. Owns the enabled state of the Clear action too.</summary>
    private void UpdateToolbarStates(BlockViewModel block)
    {
        var start = Math.Min(_selectionStart, _selectionEnd);
        var end = Math.Max(_selectionStart, _selectionEnd);
        var formats = new HashSet<string>(StringComparer.Ordinal);
        if (end > start)
            foreach (var span in block.Inline.Spans)
                if (span.RawEnd > start && span.RawStart < end) formats.Add(span.Format);

        // ToggleButton clicks set IsChecked locally, so every toggle is
        // assigned from the model here — including the mutually exclusive
        // alignment group — instead of relying on a one-way binding.
        AlignLeftButton.IsChecked = block.Align == "left";
        AlignCenterButton.IsChecked = block.Align == "center";
        AlignRightButton.IsChecked = block.Align == "right";
        BoldButton.IsChecked = formats.Contains("bold");
        ItalicButton.IsChecked = formats.Contains("italic");
        UnderlineButton.IsChecked = formats.Contains("underline");
        StrikeButton.IsChecked = formats.Contains("strike");
        SubscriptButton.IsChecked = formats.Contains("subscript");
        SuperscriptButton.IsChecked = formats.Contains("superscript");
        ClearFormatButton.IsEnabled = formats.Count > 0;
        UpdateAlignIcons();

        // Count what the user selected on screen, not the raw markdown
        // delimiters hidden in the editor.
        var displayStart = Math.Clamp(block.Inline.ToDisplay(start), 0, block.DisplayText.Length);
        var displayEnd = Math.Clamp(block.Inline.ToDisplay(end), displayStart, block.DisplayText.Length);
        var selected = block.DisplayText[displayStart..displayEnd];
        var words = selected.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries).Length;
        SelectionCountText.Text = selected.Length == 0
            ? string.Empty
            : $"{selected.Length} chars · {words} words";
    }

    private void ScheduleToolbarCheck()
    {
        DispatcherQueue.TryEnqueue(() =>
        {
            if (FocusManager.GetFocusedElement() is TextBox box && box.DataContext is BlockViewModel block)
            {
                if (box.SelectionLength > 0) ShowToolbar(box, block);
                else HideToolbar();
                return;
            }
            // A focus change can be transient (toolbar command, accelerator).
            // Visibility is owned by selection changes and explicit dismissal;
            // never hide the toolbar from this focus probe alone.
        });
    }

    private static bool IsInside(DependencyObject element, DependencyObject parent)
    {
        for (var current = VisualTreeHelper.GetParent(element); current is not null; current = VisualTreeHelper.GetParent(current))
            if (ReferenceEquals(current, parent)) return true;
        return false;
    }

    private void RefreshSelectionFromFocus()
    {
        if (FocusManager.GetFocusedElement() is TextBox box && box.DataContext is BlockViewModel block)
        {
            _selectionBlockId = block.Id;
            _selectionStart = block.Inline.ToRaw(box.SelectionStart);
            _selectionEnd = block.Inline.ToRaw(box.SelectionStart + box.SelectionLength);
        }
    }

    private void UpdateBlockTypeSelection(BlockViewModel block)
    {
        _settingBlockType = true;
        var tag = block.Type == "heading" ? $"heading:{Math.Max(1, block.HeadingLevel)}" : block.Type;
        BlockTypeBox.SelectedItem = BlockTypeBox.Items.OfType<ComboBoxItem>()
            .FirstOrDefault(i => string.Equals(i.Tag?.ToString(), tag, StringComparison.Ordinal));
        _settingBlockType = false;
    }

    private void OnBlockTypeChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_settingBlockType || _selectionBlockId.Length == 0) return;
        EnsureTextSynced();
        if (sender is not ComboBox combo || combo.SelectedItem is not ComboBoxItem item) return;
        var option = BlockCatalog.ByKey(item.Tag?.ToString() ?? string.Empty);
        if (option is null) return;
        var id = _selectionBlockId;
        var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == id);
        if (block is null) return;

        var editableHere = option.IsTextEditable || option.Key is "math" or "diagram" or "chart";
        if (!editableHere)
        {
            // Same contract as the slash menu: a structural block has no caret,
            // so continue typing in a fresh paragraph directly below it.
            ViewModel.SetBlockText(block, string.Empty);
            ViewModel.SetBlockType(id, option.Name, option.HeadingLevel);
            ViewModel.AddBlock("paragraph", id);
            ViewModel.RequestFocus(ViewModel.LastInsertedBlockId, 0);
            ApplyPendingFocus();
            return;
        }

        ViewModel.SetBlockType(id, option.Name, option.HeadingLevel);
        RefocusKeepingSelection();
    }

    private void OnAlignLeft(object sender, RoutedEventArgs e) => ApplyAlignment("left");
    private void OnAlignCenter(object sender, RoutedEventArgs e) => ApplyAlignment("center");
    private void OnAlignRight(object sender, RoutedEventArgs e) => ApplyAlignment("right");

    private void ApplyAlignment(string value)
    {
        EnsureTextSynced();
        RefreshSelectionFromFocus();
        if (_selectionBlockId.Length == 0) return;
        var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == _selectionBlockId);
        var box = block is null ? null : FindBlockTextBox(block);
        var displayCaret = block is null ? 0 : block.Inline.ToDisplay(_selectionStart);
        var before = box is null || block is null ? 0 : CaretAt(box, block, displayCaret).X;

        ViewModel.SetBlockMetadata(_selectionBlockId, "align", value);

        var after = box is null || block is null ? 0 : CaretAt(box, block, displayCaret).X;
        var parent = box is null ? null : VisualTreeHelper.GetParent(box) as FrameworkElement;
        if (box is not null && parent is not null) SlideBlockText(box, parent, before - after);
        // Refocus restores the selection, which re-targets the toolbar from its
        // current position with the same shared slide profile as the text.
        RefocusKeepingSelection();
        SyncToolbarAfterCommand();
    }

    private Storyboard? _textSlideStoryboard;

    /// <summary>Ease the rendered text from its previous alignment offset.</summary>
    private void SlideBlockText(TextBox box, FrameworkElement parent, double delta)
    {
        if (Math.Abs(delta) < 0.5) return;
        var renderedElement = FindNamed(parent, "RenderedText");
        var editorElement = FindNamed(parent, "BlockTextBox");
        var rendered = renderedElement?.RenderTransform as TranslateTransform;
        var editor = editorElement?.RenderTransform as TranslateTransform;
        if (rendered is null || editor is null) return;
        _textSlideStoryboard?.Stop();
        rendered.X = delta;
        editor.X = delta;
        var duration = Motion(SlideSpan);
        var ease = SlideEase();
        var slideRendered = new DoubleAnimation { To = 0, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true };
        var slideEditor = new DoubleAnimation { To = 0, Duration = duration, EasingFunction = ease, EnableDependentAnimation = true };
        Storyboard.SetTarget(slideRendered, rendered);
        Storyboard.SetTargetProperty(slideRendered, "X");
        Storyboard.SetTarget(slideEditor, editor);
        Storyboard.SetTargetProperty(slideEditor, "X");
        var storyboard = new Storyboard();
        storyboard.Children.Add(slideRendered);
        storyboard.Children.Add(slideEditor);
        storyboard.Completed += (_, _) => _textSlideStoryboard = null;
        _textSlideStoryboard = storyboard;
        storyboard.Begin();
    }

    private void ApplyFormat(string format)
    {
        if (_selectionBlockId.Length == 0) return;
        // The engine owns both directions: wrap a selection, unwrap an
        // already-formatted one, and insert/remove an empty pair at a caret.
        ViewModel.ToggleFormat(_selectionBlockId, _selectionStart, _selectionEnd, format);
        RestoreSelection(Math.Max(0, ViewModel.LastFormatEnd - ViewModel.LastFormatStart));
        SyncToolbarAfterCommand();
    }

    private void ApplyFormatCommand(string format)
    {
        EnsureTextSynced();
        RefreshSelectionFromFocus();
        ApplyFormat(format);
    }

    /// <summary>Normal visibility/selection events refresh the toolbar, but a
    /// command can fail or leave a collapsed caret. Re-read the model so no
    /// toggle keeps the value a click gave it.</summary>
    private void SyncToolbarAfterCommand()
        => DispatcherQueue.TryEnqueue(() =>
        {
            if (SelectionToolbar.DataContext is BlockViewModel block) UpdateToolbarStates(block);
        });

    private void RestoreSelection(int length)
    {
        _restoreStart = Math.Clamp(ViewModel.LastFormatStart, 0, int.MaxValue);
        _restoreLength = Math.Max(0, length);
        _restoreSelection = true;
        ViewModel.RequestFocus(_selectionBlockId, _restoreStart);
        ApplyPendingFocus();
    }

    private void RefocusKeepingSelection()
    {
        if (_selectionBlockId.Length == 0) return;
        _restoreStart = Math.Clamp(_selectionStart, 0, int.MaxValue);
        _restoreLength = Math.Max(0, _selectionEnd - _selectionStart);
        _restoreSelection = true;
        ViewModel.RequestFocus(_selectionBlockId, _restoreStart);
        ApplyPendingFocus();
    }

    private void OnBold(object sender, RoutedEventArgs e) => ApplyFormatCommand("bold");
    private void OnItalic(object sender, RoutedEventArgs e) => ApplyFormatCommand("italic");
    private void OnUnderline(object sender, RoutedEventArgs e) => ApplyFormatCommand("underline");
    private void OnStrike(object sender, RoutedEventArgs e) => ApplyFormatCommand("strike");
    private void OnSubscript(object sender, RoutedEventArgs e) => ApplyFormatCommand("subscript");
    private void OnSuperscript(object sender, RoutedEventArgs e) => ApplyFormatCommand("superscript");

    private void OnClearFormat(object sender, RoutedEventArgs e)
    {
        EnsureTextSynced();
        RefreshSelectionFromFocus();
        if (_selectionBlockId.Length == 0) return;
        ViewModel.ClearBlockFormat(_selectionBlockId, _selectionStart, _selectionEnd);
        RestoreSelection(Math.Max(0, ViewModel.LastFormatEnd - ViewModel.LastFormatStart));
        SyncToolbarAfterCommand();
    }

    private void OnAccelBold(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    { ApplyFormatCommand("bold"); args.Handled = true; }

    private void OnAccelItalic(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    { ApplyFormatCommand("italic"); args.Handled = true; }

    private void OnAccelUnderline(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    { ApplyFormatCommand("underline"); args.Handled = true; }

    private void OnAccelUndo(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    { Undo(); args.Handled = true; }

    private void OnAccelRedo(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    { Redo(); args.Handled = true; }

    private void Undo()
    {
        EnsureTextSynced();
        _settingDisplay = true;
        try
        {
            ViewModel.Undo();
            foreach (var b in ViewModel.Blocks) _lastDisplay[b.Id] = b.DisplayText;
        }
        finally { _settingDisplay = false; }
        ApplyPendingFocus();
    }

    private void Redo()
    {
        EnsureTextSynced();
        _settingDisplay = true;
        try
        {
            ViewModel.Redo();
            foreach (var b in ViewModel.Blocks) _lastDisplay[b.Id] = b.DisplayText;
        }
        finally { _settingDisplay = false; }
        ApplyPendingFocus();
    }

    private void OnBlockGotFocus(object sender, RoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not BlockViewModel block) return;
        block.IsFocused = true;
        ViewModel.BreakUndoCoalesce();
        var rawCaret = block.Inline.ToRaw(box.SelectionStart);
        ApplyReveal(box, block.Inline.SpanAtRaw(rawCaret));
        _selectionBlockId = block.Id;
        _selectionStart = rawCaret;
        _selectionEnd = rawCaret;
        ViewModel.SetSelection(_selectionBlockId, _selectionStart, _selectionEnd);
        RefreshRendered(box);
        UpdateBlockTypeSelection(block);
        UpdateCaret(box);
    }

    private void OnBlockLostFocus(object sender, RoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not BlockViewModel block) return;
        HideLinkSuggestions();
        // Flush the newest display text into the engine BEFORE dropping the
        // queued snapshot, otherwise clicking a toolbar button can discard
        // whatever was just typed.
        _syncRefocusAllowed = false;
        EnsureTextSynced();
        _syncRefocusAllowed = true;
        _pendingText.Remove(block.Id);
        var displayStart = Math.Clamp(box.SelectionStart, 0, box.Text.Length);
        var displayEnd = Math.Clamp(box.SelectionStart + box.SelectionLength, displayStart, box.Text.Length);
        // Map raw offsets BEFORE hiding the revealed span, while block.Inline
        // still matches box.Text.
        _selectionBlockId = block.Id;
        _selectionStart = block.Inline.ToRaw(displayStart);
        _selectionEnd = block.Inline.ToRaw(displayEnd);
        block.SetRevealedSpan(-1);
        _settingDisplay = true;
        if (box.Text != block.DisplayText) box.Text = block.DisplayText;
        _settingDisplay = false;
        block.IsFocused = false;
        RefreshRendered(box);
        UpdateCaret(box);
        ScheduleToolbarCheck();
    }

    private void OnBlockTextChanging(TextBox sender, TextBoxTextChangingEventArgs args)
    {
        if (_settingDisplay || _applyingReveal) return;
        if (sender.DataContext is not BlockViewModel block) return;
        // The TextBox shows display text; the engine stores the raw markdown.
        // Diff the old and new display text and splice exactly that edit into
        // the raw string — far safer than reconstructing the whole string.
        var newDisplay = NormalizeText(sender.Text);
        if (newDisplay == block.DisplayText && !_pendingText.ContainsKey(block.Id))
        {
            _lastDisplay[block.Id] = newDisplay;
            return;
        }
        var oldDisplay = _lastDisplay.TryGetValue(block.Id, out var previous)
            ? previous : block.DisplayText;
        if (newDisplay == oldDisplay) return;

        UpdateLinkSuggestions(sender, block);

        // Only an empty paragraph can open the block menu. A '/' typed into a
        // rendered heading, list item or any other block stays literal text.
        // Defer until the text is committed to the engine so the raw/display
        // caret mapping is accurate.
        if (!_menuOpen && string.Equals(block.Type, "paragraph", StringComparison.Ordinal)
            && oldDisplay.Length == 0 && newDisplay.Length == 1 && newDisplay[0] == '/')
        {
            var blockId = block.Id;
            DispatcherQueue.TryEnqueue(() => ConsumeSlashAndOpen(blockId, 1));
        }

        var text = InlineTextModel.ApplyDisplayEdit(block.Inline, oldDisplay, newDisplay);
        _lastDisplay[block.Id] = newDisplay;
        // Coalesce rapid TextChanging events into one dispatcher callback so a
        // burst of keystrokes cannot enqueue stale text snapshots out of order.
        var auto = text.EndsWith(' ') || text.EndsWith("```", StringComparison.Ordinal)
            || text is "---" or "***" or "___";
        _pendingText[block.Id] = (text, _pendingText.TryGetValue(block.Id, out var old) ? old.AutoFormat || auto : auto);
        if (_textSyncQueued) return;
        _textSyncQueued = true;
        DispatcherQueue.TryEnqueue(FlushTextSync);
    }

    // A sync caused by losing focus must not pull focus back for auto-format.
    private bool _syncRefocusAllowed = true;

    private void FlushTextSync()
    {
        _textSyncQueued = false;
        if (_pendingText.Count == 0) return;
        var pending = _pendingText.ToList();
        _pendingText.Clear();
        foreach (var (id, (text, autoFormat)) in pending)
        {
            var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == id);
            if (block is null) continue;
            ViewModel.SetBlockText(block, text, coalesce: true);
            _lastDisplay[id] = block.DisplayText;
            if (block.IsFocused && FindBlockTextBox(block) is { } activeBox)
            {
                var rawStart = block.Inline.ToRaw(activeBox.SelectionStart);
                var rawEnd = block.Inline.ToRaw(activeBox.SelectionStart + activeBox.SelectionLength);
                ViewModel.SetSelection(block.Id, rawStart, rawEnd, updateLatestHistory: true);
                RefreshRendered(activeBox);
            }
            if (!autoFormat || !_syncRefocusAllowed) continue;
            // AutoFormatBlock installs its own focus target (a divider, for
            // instance, converts into a rule plus a fresh paragraph). Never
            // overwrite it with the pre-conversion caret position.
            if (!ViewModel.AutoFormatBlock(block, text))
                ViewModel.RequestFocus(block.Id, text.Length);
            ApplyPendingFocus();
        }
    }

    /// <summary>Synchronise queued text into the engine before a structural
    /// command reads the model (Enter, Backspace, paste, shortcuts).</summary>
    private void EnsureTextSynced()
    {
        if (!_textSyncQueued) return;
        FlushTextSync();
    }

    private void OnBlockKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not BlockViewModel block) return;
        EnsureTextSynced();
        if (_linkMenuOpen)
        {
            switch (e.Key)
            {
                case VirtualKey.Down:
                case VirtualKey.Up:
                    e.Handled = true;
                    var count = LinkSuggestionList.Items.Count;
                    if (count > 0)
                        LinkSuggestionList.SelectedIndex = BlockCatalog.WrapIndex(
                            LinkSuggestionList.SelectedIndex + (e.Key == VirtualKey.Down ? 1 : -1), count);
                    return;
                case VirtualKey.Enter:
                case VirtualKey.Tab:
                    e.Handled = true;
                    InsertLinkSuggestion();
                    return;
                case VirtualKey.Escape:
                    e.Handled = true;
                    HideLinkSuggestions();
                    return;
            }
        }
        var caret = box.SelectionStart;
        var text = box.Text;
        var model = block.Inline;
        var rawCaret = model.ToRaw(caret);
        var shift = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift)
            .HasFlag(CoreVirtualKeyStates.Down);
        var ctrl = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Control)
            .HasFlag(CoreVirtualKeyStates.Down);
        var alt = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Menu)
            .HasFlag(CoreVirtualKeyStates.Down);

        if (ctrl && !alt && e.Key == VirtualKey.Z)
        {
            e.Handled = true;
            if (shift) Redo();
            else Undo();
            return;
        }
        if (ctrl && !alt && !shift && e.Key == VirtualKey.Y)
        {
            e.Handled = true;
            Redo();
            return;
        }

        if (alt && (e.Key == VirtualKey.Up || e.Key == VirtualKey.Down))
        {
            e.Handled = true;
            MoveBlockKeyboard(block, e.Key == VirtualKey.Up ? -1 : 1);
            return;
        }

        if (!alt && !ctrl && (e.Key == VirtualKey.Up || e.Key == VirtualKey.Down))
        {
            var movingUp = e.Key == VirtualKey.Up;
            var caretPos = CaretAt(box, block, Math.Clamp(box.SelectionStart, 0, box.Text.Length));
            var boundaryPos = CaretAt(box, block, movingUp ? 0 : box.Text.Length);
            var atBoundary = movingUp ? caretPos.Y <= boundaryPos.Y + 1 : caretPos.Y >= boundaryPos.Y - 1;
            if (atBoundary)
            {
                var idx = ViewModel.Blocks.IndexOf(block);
                var step = movingUp ? -1 : 1;
                for (var i = idx + step; i >= 0 && i < ViewModel.Blocks.Count; i += step)
                {
                    var neighbor = ViewModel.Blocks[i];
                    if (!neighbor.IsEditable) continue;
                    e.Handled = true;
                    var targetRaw = Math.Clamp(neighbor.Inline.ToRaw(box.SelectionStart), 0, neighbor.Text.Length);
                    ViewModel.RequestFocus(neighbor.Id, targetRaw);
                    ApplyPendingFocus();
                    return;
                }
            }
        }

        if (e.Key == VirtualKey.Back && box.SelectionLength == 0 && rawCaret == 0)
        {
            e.Handled = true;
            ViewModel.HandleBackspace(block, 0);
            ApplyPendingFocus();
            return;
        }

        if (e.Key == VirtualKey.Enter)
        {
            e.Handled = true;
            var displayStart = Math.Min(box.SelectionStart, box.SelectionStart + box.SelectionLength);
            var displayEnd = Math.Max(box.SelectionStart, box.SelectionStart + box.SelectionLength);
            var rawStart = model.ToRaw(displayStart);
            var rawEnd = model.ToRaw(displayEnd);
            var replacedDisplay = displayStart == displayEnd ? text : text.Remove(displayStart, displayEnd - displayStart);
            var rawReplaced = model.ToRawText(replacedDisplay);
            if (rawReplaced != block.Text) ViewModel.SetBlockText(block, rawReplaced);

            if (shift)
            {
                // Soft break inside the same block; all offsets are raw here.
                var rawWithBreak = rawReplaced.Insert(Math.Clamp(rawStart, 0, rawReplaced.Length), "\n");
                _pendingText.Remove(block.Id);
                ViewModel.SetBlockText(block, rawWithBreak);
                ViewModel.RequestFocus(block.Id, Math.Clamp(rawStart + 1, 0, rawWithBreak.Length));
            }
            else
            {
                var listType = block.Type is "numberedList" or "bullet" or "todo" ? block.Type : string.Empty;
                ViewModel.BeginUndoGroup();
                try
                {
                    ViewModel.SplitBlock(block.Id, Math.Clamp(rawStart, 0, rawReplaced.Length));
                    var newId = ViewModel.LastInsertedBlockId;
                    // Enter continues a non-empty list; an empty item exits it.
                    if (newId.Length > 0 && listType.Length > 0 && rawReplaced.Length > 0)
                    {
                        var created = ViewModel.Blocks.FirstOrDefault(b => b.Id == newId);
                        if (created is not null && created.Type != listType)
                            ViewModel.SetBlockType(newId, listType);
                    }
                    if (newId.Length > 0) ViewModel.RequestFocus(newId, 0);
                }
                finally { ViewModel.EndUndoGroup(); }
            }
            ApplyPendingFocus();
            return;
        }

        if (e.Key == VirtualKey.Tab)
        {
            e.Handled = true;
            if (block.Type is "bullet" or "numberedList" or "todo" or "toggle")
            {
                ViewModel.IndentBlock(block.Id, shift ? -1 : 1);
            }
            else
            {
                var index = ViewModel.Blocks.IndexOf(block);
                var delta = shift ? -1 : 1;
                if (index + delta >= 0 && index + delta < ViewModel.Blocks.Count)
                    ViewModel.RequestFocus(ViewModel.Blocks[index + delta].Id, shift ? -1 : 0);
            }
            ApplyPendingFocus();
        }
    }

    private void MoveBlockKeyboard(BlockViewModel block, int delta)
    {
        var siblings = ViewModel.Blocks
            .Where(b => string.Equals(b.ParentId, block.ParentId, StringComparison.Ordinal))
            .ToList();
        var index = siblings.FindIndex(b => b.Id == block.Id);
        var destination = index + delta;
        if (index < 0 || destination < 0 || destination > siblings.Count)
        {
            ViewModel.Status = "No room to move this block.";
            return;
        }
        ViewModel.MoveBlockToParent(block.Id, block.ParentId, destination);
        ViewModel.RequestFocus(block.Id, -1);
        ApplyPendingFocus();
    }

    /// <summary>The Paste event covers both Ctrl+V and the context menu, so
    /// structured content is parsed no matter how the user pastes it.</summary>
    private async void OnBlockPaste(object sender, TextControlPasteEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not BlockViewModel block) return;
        e.Handled = true;
        await PasteStructuredAsync(block, block.Inline.ToRaw(box.SelectionStart),
            block.Inline.ToRaw(box.SelectionStart + box.SelectionLength));
    }

    private async Task PasteStructuredAsync(BlockViewModel block, int start, int end)
    {
        EnsureTextSynced();
        var plain = string.Empty;
        try
        {
            var view = Clipboard.GetContent();
            var markdown = string.Empty;
            if (view.Contains("HTML Format"))
            {
                var html = HtmlToMarkdown.StripHtmlHeaders(await view.GetHtmlFormatAsync());
                markdown = ViewModel.HtmlToMarkdown(html);
            }
            plain = await view.GetTextAsync();
            if (!MarkdownParser.LooksLikeMarkdown(markdown)) markdown = plain;
            if (MarkdownParser.LooksLikeMarkdown(markdown))
            {
                ViewModel.ImportMarkdownAt(markdown, block.Id, start, end);
                ApplyPendingFocus();
                return;
            }
        }
        catch { /* clipboard unavailable */ }

        if (plain.Length == 0) return;
        var source = ViewModel.Blocks.FirstOrDefault(b => b.Id == block.Id);
        if (source is null) return;
        var text = source.Text.Remove(Math.Clamp(start, 0, source.Text.Length),
            Math.Clamp(end, start, source.Text.Length) - Math.Clamp(start, 0, source.Text.Length))
            .Insert(Math.Clamp(start, 0, source.Text.Length), plain);
        ViewModel.SetBlockText(source, text);
        ViewModel.RequestFocus(block.Id, Math.Clamp(start, 0, text.Length) + plain.Length);
        ApplyPendingFocus();
    }

    private void OnInsertParagraph(object sender, RoutedEventArgs e)
    {
        EnsureTextSynced();
        ViewModel.AddBlock("paragraph", CurrentAnchorId());
        var id = ViewModel.LastInsertedBlockId;
        if (id.Length > 0) ViewModel.RequestFocus(id, 0);
        ApplyPendingFocus();
    }

    private string CurrentAnchorId()
    {
        RefreshSelectionFromFocus();
        return _selectionBlockId;
    }

    private void OnInsertBlockType(object sender, RoutedEventArgs e)
    {
        var spec = (sender as MenuFlyoutItem)?.Tag?.ToString() ?? "paragraph";
        var parts = spec.Split(':');
        var level = parts.Length > 1 && int.TryParse(parts[1], out var parsed) ? parsed : 0;
        EnsureTextSynced();
        ViewModel.AddBlock(parts[0], CurrentAnchorId());
        var id = ViewModel.LastInsertedBlockId;
        if (id.Length > 0 && level > 0) ViewModel.SetBlockType(id, "heading", level);
        if (id.Length > 0 && parts[0] == "columns") ViewModel.AddColumnChildren(id);
        if (id.Length > 0 && BlockCatalog.ByKey(parts[0]) is { } inserted
            && !inserted.IsTextEditable && parts[0] is not ("math" or "diagram" or "chart"))
        {
            // Structural blocks cannot take the caret; continue in a fresh
            // paragraph directly below instead of leaving focus stranded.
            ViewModel.AddBlock("paragraph", id);
            ViewModel.RequestFocus(ViewModel.LastInsertedBlockId, 0);
        }
        else if (id.Length > 0) ViewModel.RequestFocus(id, 0);
        ApplyPendingFocus();
    }

    private void OnImportMarkdown(object sender, RoutedEventArgs e) => _ = ImportMarkdownAsync();

    private async Task ImportMarkdownAsync()
    {
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add(".md");
        picker.FileTypeFilter.Add(".markdown");
        picker.FileTypeFilter.Add(".html");
        picker.FileTypeFilter.Add(".htm");
        picker.FileTypeFilter.Add(".txt");
        var window = App.CurrentWindow as MainWindow;
        if (window is not null)
            WinRT.Interop.InitializeWithWindow.Initialize(picker, new nint(unchecked((long)window.AppWindow.Id.Value)));
        var file = await picker.PickSingleFileAsync();
        if (file is null) return;
        var text = await Windows.Storage.FileIO.ReadTextAsync(file);
        EnsureTextSynced();
        ViewModel.ImportMarkdown(text, append: true);
        FocusLastBlock();
    }

    private void OnNewNote(object sender, RoutedEventArgs e)
    {
        EnsureTextSynced();
        App.ViewModel.NewDocument("Untitled");
        FocusLastBlock();
    }

    private void FocusLastBlock()
    {
        var last = ViewModel.Blocks.LastOrDefault();
        if (last is null) return;
        ViewModel.RequestFocus(last.Id, -1);
        ApplyPendingFocus();
    }

    private static FrameworkElement? FindNamed(DependencyObject root, string name)
    {
        var count = VisualTreeHelper.GetChildrenCount(root);
        for (var i = 0; i < count; ++i)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is FrameworkElement element && element.Name == name) return element;
            var nested = FindNamed(child, name);
            if (nested is not null) return nested;
        }
        return null;
    }

    private static FrameworkElement? FindTagged(DependencyObject root, string tag)
    {
        var count = VisualTreeHelper.GetChildrenCount(root);
        for (var i = 0; i < count; ++i)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is FrameworkElement element && string.Equals(element.Tag?.ToString(), tag, StringComparison.Ordinal))
                return element;
            var nested = FindTagged(child, tag);
            if (nested is not null) return nested;
        }
        return null;
    }

    private TextBox? FindBlockTextBox(BlockViewModel block)
    {
        // Search the whole editor first: a block may be realised inside a
        // nested layout instead of as a direct ListView container.
        if (FindTagged(EditorRoot, block.Id) is TextBox tagged) return tagged;
        var container = BlocksList.ContainerFromItem(block) as FrameworkElement;
        return container is null ? null : FindNamed(container, "BlockTextBox") as TextBox;
    }

    private static ScrollViewer? FindScrollViewer(DependencyObject root)
    {
        var count = VisualTreeHelper.GetChildrenCount(root);
        for (var i = 0; i < count; ++i)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is ScrollViewer viewer) return viewer;
            var nested = FindScrollViewer(child);
            if (nested is not null) return nested;
        }
        return null;
    }

    /// <summary>Measure the real first-line box with the block's own font, so
    /// the gutter band matches the text instead of an estimated formula.</summary>
    private static void MeasureFirstLine(BlockViewModel block)
    {
        var probe = new TextBlock
        {
            Text = "Hg",
            FontFamily = block.FontFamily,
            FontSize = block.FontSize,
            FontWeight = block.FontWeight,
            Padding = new Thickness(0, 4, 0, 4),
            TextWrapping = TextWrapping.NoWrap
        };
        probe.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
        block.SetFirstLineHeight(probe.DesiredSize.Height);
    }

    private void OnContentSizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (sender is FrameworkElement element && element.DataContext is BlockViewModel block)
            MeasureFirstLine(block);
    }

    private void OnBlockSizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (sender is FrameworkElement element && element.DataContext is BlockViewModel block)
        {
            block.BlockHeight = e.NewSize.Height;
            MeasureFirstLine(block);
        }
    }

    private void OnBlockPointerEntered(object sender, PointerRoutedEventArgs e)
    {
        if (_dragging || sender is not FrameworkElement root) return;
        if (FindNamed(root, "GripArea") is { } grip) grip.Opacity = 1;
    }

    private void OnBlockPointerExited(object sender, PointerRoutedEventArgs e)
    {
        if (_dragging || sender is not FrameworkElement root) return;
        if (FindNamed(root, "GripArea") is { } grip) grip.Opacity = 0;
    }

    private void OnGripPressed(object sender, PointerRoutedEventArgs e)
    {
        if (sender is not FrameworkElement grip || grip.DataContext is not BlockViewModel block) return;
        _gripElement = grip;
        _dragId = block.Id;
        _sourceIndex = ViewModel.Blocks.IndexOf(block);
        if (_sourceIndex < 0) return;
        _dragPointerId = e.Pointer.PointerId;
        _dragPointer = e.Pointer;
        // Capture on press, not after the hold timer: a quick release outside
        // the list must still cancel the pending drag.
        if (_dragPointer is not null) BlocksList.CapturePointer(_dragPointer);
        _pointerY = e.GetCurrentPoint(BlocksList).Position.Y;
        _pointerStartY = _pointerY;
        var sourceContainer = BlocksList.ContainerFromIndex(_sourceIndex) as FrameworkElement;
        _dragHeight = sourceContainer?.ActualHeight ?? 48;

        _holdTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(200) };
        _holdTimer.Tick += (_, _) => BeginDrag();
        _holdTimer.Start();
    }

    private void BeginDrag()
    {
        _holdTimer?.Stop();
        if (_sourceIndex < 0) return;
        _dragging = true;
        _dropTargetComputed = false;
        _targetIndex = _sourceIndex;
        var container = BlocksList.ContainerFromIndex(_sourceIndex) as FrameworkElement;
        if (container is not null)
        {
            var group = new TransformGroup();
            group.Children.Add(new TranslateTransform());
            group.Children.Add(new ScaleTransform { ScaleX = 1.02, ScaleY = 1.02 });
            container.RenderTransform = group;
            container.Opacity = 0.90;
        }
        var viewer = FindScrollViewer(BlocksList);
        if (viewer is not null)
        {
            _autoScrollTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(16) };
            _autoScrollTimer.Tick += (_, _) => AutoScroll(viewer);
            _autoScrollTimer.Start();
        }
        ApplyDisplacement(_sourceIndex, animate: false);
    }

    private void AutoScroll(ScrollViewer viewer)
    {
        var rect = viewer.TransformToVisual(null).TransformBounds(
            new Windows.Foundation.Rect(0, 0, viewer.ActualWidth, viewer.ActualHeight));
        var y = _pointerY;
        if (y < rect.Top + 40) viewer.ChangeView(null, viewer.VerticalOffset - 12, null);
        else if (y > rect.Bottom - 40) viewer.ChangeView(null, viewer.VerticalOffset + 12, null);
    }

    private int ComputeInsertionIndex(double y)
    {
        for (var i = 0; i < ViewModel.Blocks.Count; ++i)
        {
            if (BlocksList.ContainerFromIndex(i) is not FrameworkElement container) continue;
            var top = container.TransformToVisual(BlocksList)
                .TransformPoint(new Windows.Foundation.Point(0, 0)).Y;
            if (y < top + container.ActualHeight / 2) return i;
        }
        return ViewModel.Blocks.Count;
    }

    private void ShowDropIndicator(int insertion)
    {
        FrameworkElement? anchor = null;
        var atBottom = false;
        if (insertion < ViewModel.Blocks.Count)
            anchor = BlocksList.ContainerFromIndex(insertion) as FrameworkElement;
        else
        {
            anchor = BlocksList.ContainerFromIndex(ViewModel.Blocks.Count - 1) as FrameworkElement;
            atBottom = true;
        }
        if (anchor is null)
        {
            DropIndicator.Visibility = Visibility.Collapsed;
            return;
        }
        var point = atBottom
            ? anchor.TransformToVisual(DragOverlay).TransformPoint(new Windows.Foundation.Point(0, anchor.ActualHeight))
            : anchor.TransformToVisual(DragOverlay).TransformPoint(new Windows.Foundation.Point(0, 0));
        Canvas.SetLeft(DropIndicator, 0);
        Canvas.SetTop(DropIndicator, point.Y - 1);
        DropIndicator.Width = DragOverlay.ActualWidth;
        DropIndicator.Visibility = Visibility.Visible;
    }

    private void OnBlocksPointerMoved(object sender, PointerRoutedEventArgs e)
    {
        if (!_dragging || e.Pointer.PointerId != _dragPointerId) return;
        _pointerY = e.GetCurrentPoint(BlocksList).Position.Y;
        var delta = _pointerY - _pointerStartY;

        var container = BlocksList.ContainerFromIndex(_sourceIndex) as FrameworkElement;
        if (container?.RenderTransform is TransformGroup group &&
            group.Children.FirstOrDefault(c => c is TranslateTransform) is TranslateTransform translate)
            translate.Y = delta;

        var insertion = ComputeInsertionIndex(_pointerY);
        var target = Math.Clamp(insertion > _sourceIndex ? insertion - 1 : insertion,
            0, Math.Max(0, ViewModel.Blocks.Count - 2));
        ComputeDropTarget(insertion);
        if (target != _targetIndex) ApplyDisplacement(target, animate: true);
        ShowDropIndicator(insertion);
    }

    private void ComputeDropTarget(int insertion)
    {
        var remaining = ViewModel.Blocks.Where(b => b.Id != _dragId).ToList();
        var flatIndex = Math.Clamp(insertion > _sourceIndex ? insertion - 1 : insertion,
            0, remaining.Count);
        BlockViewModel? neighbor = flatIndex < remaining.Count ? remaining[flatIndex] : null;
        var after = neighbor is null;

        _dragParent = neighbor?.ParentId ?? string.Empty;
        var siblings = remaining
            .Where(b => string.Equals(b.ParentId, _dragParent, StringComparison.Ordinal))
            .ToList();
        var index = neighbor is null ? siblings.Count : siblings.FindIndex(b => b.Id == neighbor.Id);
        if (index < 0) index = siblings.Count;
        if (after) index++;
        _dragDestination = Math.Clamp(index, 0, siblings.Count);
        _dropTargetComputed = true;
    }

    private void ApplyDisplacement(int target, bool animate)
    {
        _targetIndex = target;
        for (var i = 0; i < ViewModel.Blocks.Count; ++i)
        {
            if (i == _sourceIndex) continue;
            var item = BlocksList.ContainerFromIndex(i) as FrameworkElement;
            if (item is null) continue;
            double offset = 0;
            if (_sourceIndex < target && i > _sourceIndex && i <= target) offset = -_dragHeight;
            else if (target < _sourceIndex && i >= target && i < _sourceIndex) offset = _dragHeight;
            SetTranslate(item, offset, animate);
        }
    }

    private static void SetTranslate(FrameworkElement element, double y, bool animate)
    {
        if (element.RenderTransform is not TransformGroup group)
        {
            group = new TransformGroup();
            group.Children.Add(new TranslateTransform());
            element.RenderTransform = group;
        }
        var translate = group.Children.OfType<TranslateTransform>().FirstOrDefault();
        if (translate is null) return;
        if (!animate)
        {
            translate.Y = y;
            return;
        }
        var storyboard = new Storyboard();
        var animation = new DoubleAnimation
        {
            To = y,
            Duration = AnimationsEnabled ? TimeSpan.FromMilliseconds(220) : TimeSpan.Zero,
            EasingFunction = new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 1.15 }
        };
        Storyboard.SetTarget(animation, translate);
        Storyboard.SetTargetProperty(animation, "Y");
        storyboard.Children.Add(animation);
        storyboard.Begin();
    }

    private void OnBlocksPointerReleased(object sender, PointerRoutedEventArgs e)
    {
        if (e.Pointer.PointerId != _dragPointerId) return;
        if (!_dragging)
        {
            _holdTimer?.Stop();
            _dragId = string.Empty;
            _sourceIndex = -1;
            return;
        }
        EndDrag(commit: true);
    }

    private void OnBlocksPointerCanceled(object sender, PointerRoutedEventArgs e)
    {
        if (e.Pointer.PointerId != _dragPointerId) return;
        if (_dragging) EndDrag(commit: false);
        else _holdTimer?.Stop();
    }

    private void EndDrag(bool commit)
    {
        _holdTimer?.Stop();
        _autoScrollTimer?.Stop();
        DropIndicator.Visibility = Visibility.Collapsed;
        try { if (_dragPointer is not null) BlocksList.ReleasePointerCapture(_dragPointer); }
        catch { /* capture may already be released */ }
        var id = _dragId;
        var parent = _dragParent;
        var destination = _dragDestination;
        _dragging = false;

        if (commit && id.Length > 0 && _dropTargetComputed)
        {
            // Commit before resetting transforms: otherwise the dragged block
            // visibly jumps back to its old slot before moving to the new one.
            ViewModel.MoveBlockToParent(id, parent, destination);
            ViewModel.RequestFocus(id, -1);
        }
        _dragId = string.Empty;
        _sourceIndex = -1;
        _targetIndex = -2;

        DispatcherQueue.TryEnqueue(() =>
        {
            ResetTransforms();
            ApplyPendingFocus();
        });
    }

    private void ResetTransforms()
    {
        for (var i = 0; i < ViewModel.Blocks.Count; ++i)
        {
            var item = BlocksList.ContainerFromIndex(i) as FrameworkElement;
            if (item is null) continue;
            item.RenderTransform = null;
            item.Opacity = 1;
        }
        for (var i = 0; i < ViewModel.Blocks.Count; ++i)
        {
            if (BlocksList.ContainerFromIndex(i) is not FrameworkElement container) continue;
            if (FindNamed(container, "GripArea") is { } grip) grip.Opacity = 0.35;
        }
    }

    // ---------- block actions ----------
    private readonly ObservableCollection<string> _linkOptions = new();
    private bool _linkMenuOpen;
    private string _linkBlockId = string.Empty;
    private int _linkDisplayStart;
    private int _linkDisplayCaret;

    private void HideLinkSuggestions()
    {
        if (!_linkMenuOpen) return;
        _linkMenuOpen = false;
        LinkSuggestions.Visibility = Visibility.Collapsed;
    }

    /// <summary>Suggest note titles while typing [[…]]. The popup never takes
    /// focus: the block TextBox keeps the caret and the keyboard handler below
    /// owns selection and commit.</summary>
    private void UpdateLinkSuggestions(TextBox box, BlockViewModel block)
    {
        var display = box.Text;
        var caret = Math.Clamp(box.SelectionStart, 0, display.Length);
        var open = display.LastIndexOf("[[", Math.Max(0, caret - 1), StringComparison.Ordinal);
        if (open < 0 || display.IndexOf("]]", open, StringComparison.Ordinal) >= 0
            || display[(open + 2)..caret].Contains('\n'))
        {
            HideLinkSuggestions();
            return;
        }

        var query = display[(open + 2)..caret];
        var titles = App.ViewModel.Documents.Select(d => d.Title)
            .Where(t => t.Length > 0 && t.Contains(query, StringComparison.OrdinalIgnoreCase))
            .Take(8).ToList();
        if (titles.Count == 0) { HideLinkSuggestions(); return; }

        _linkOptions.Clear();
        foreach (var title in titles) _linkOptions.Add(title);
        _linkBlockId = block.Id;
        _linkDisplayStart = open;
        _linkDisplayCaret = caret;
        LinkSuggestionList.SelectedIndex = 0;
        _linkMenuOpen = true;

        var point = CaretAt(box, block, caret);
        var anchor = box.TransformToVisual(EditorRoot)
            .TransformBounds(new Rect(point.X, point.Y, 1, point.LineHeight));
        LinkSuggestions.Visibility = Visibility.Visible;
        LinkSuggestions.UpdateLayout();
        var height = Math.Min(200, Math.Max(56, LinkSuggestions.ActualHeight));
        var left = Math.Clamp(anchor.Left, 8, Math.Max(8, EditorRoot.ActualWidth - 248));
        var top = anchor.Bottom + 6 + height <= EditorRoot.ActualHeight - 8
            ? anchor.Bottom + 6 : Math.Max(8, anchor.Top - height - 6);
        LinkSuggestions.Margin = new Thickness(left, top, 0, 0);
    }

    private void InsertLinkSuggestion()
    {
        var title = LinkSuggestionList.SelectedItem as string;
        var block = ViewModel.Blocks.FirstOrDefault(b => b.Id == _linkBlockId);
        var box = block is null ? null : FindBlockTextBox(block);
        if (title is null || block is null || box is null) { HideLinkSuggestions(); return; }
        var display = box.Text;
        var caret = Math.Clamp(_linkDisplayCaret, 0, display.Length);
        var start = Math.Clamp(_linkDisplayStart, 0, caret);
        var next = display[..start] + "[[" + title + "]]" + display[caret..];
        var raw = InlineTextModel.ApplyDisplayEdit(block.Inline, display, next);
        ViewModel.SetBlockText(block, raw);
        _lastDisplay[block.Id] = block.DisplayText;
        _settingDisplay = true;
        box.Text = block.DisplayText;
        box.SelectionStart = Math.Clamp(start + title.Length + 4, 0, box.Text.Length);
        _settingDisplay = false;
        RefreshRendered(box);
        UpdateCaret(box);
        HideLinkSuggestions();
    }

    private void OnLinkSuggestionClicked(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is string) LinkSuggestionList.SelectedItem = e.ClickedItem;
        InsertLinkSuggestion();
    }

    private string _imageMenuBlockId = string.Empty;

    private void OnImageMenuOpened(object sender, object e)
    {
        if (sender is FlyoutBase flyout && flyout.Target is FrameworkElement target)
            _imageMenuBlockId = target.Tag?.ToString() ?? string.Empty;
    }

    private BlockViewModel? BlockFromSender(FrameworkElement element)
    {
        var tag = element.Tag?.ToString();
        return element.DataContext as BlockViewModel
            ?? ViewModel.Blocks.FirstOrDefault(b => b.Id == tag)
            ?? ViewModel.Blocks.FirstOrDefault(b => b.Id == _imageMenuBlockId);
    }

    private void OnDeleteBlock(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement element && BlockFromSender(element) is { } block)
        {
            EnsureTextSynced();
            ViewModel.DeleteBlock(block.Id);
            ApplyPendingFocus();
        }
    }

    private void OnToggleCollapse(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement element && BlockFromSender(element) is { } block)
            ViewModel.ToggleCollapsed(block.Id);
    }

    private async void OnChangeImage(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement element || BlockFromSender(element) is not { } block) return;
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add(".png");
        picker.FileTypeFilter.Add(".jpg");
        picker.FileTypeFilter.Add(".jpeg");
        picker.FileTypeFilter.Add(".gif");
        picker.FileTypeFilter.Add(".webp");
        picker.FileTypeFilter.Add(".bmp");
        if (App.CurrentWindow is MainWindow window)
            WinRT.Interop.InitializeWithWindow.Initialize(picker, new nint(unchecked((long)window.AppWindow.Id.Value)));
        var file = await picker.PickSingleFileAsync();
        if (file is not null) await ViewModel.SetImageFromFile(block.Id, file);
    }

    private async void OnSetImageUrl(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement element || BlockFromSender(element) is not { } block) return;
        var input = new TextBox { PlaceholderText = "https://example.com/image.png", Header = "Image URL" };
        var dialog = new ContentDialog
        {
            Title = "Image from a URL",
            Content = input,
            PrimaryButtonText = "Set",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = EditorRoot.XamlRoot
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        if (!string.IsNullOrWhiteSpace(input.Text)) ViewModel.SetImageSource(block.Id, input.Text);
    }

    private void OnImageWidth(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement element || BlockFromSender(element) is not { } block) return;
        var tag = (element as MenuFlyoutItem)?.Tag?.ToString();
        if (double.TryParse(tag, System.Globalization.NumberStyles.Float,
                System.Globalization.CultureInfo.InvariantCulture, out var ratio))
            ViewModel.SetImageWidth(block.Id, ratio);
    }

    private void CommitTableCell(TextBox box, TableCellViewModel cell)
    {
        if (box.DataContext is not BlockViewModel block) return;
        ViewModel.SetTableCell(block.Id, cell.RowId, cell.ColumnId, cell.Text);
    }

    private void OnTableCellLostFocus(object sender, RoutedEventArgs e)
    {
        if (sender is TextBox box && box.DataContext is TableCellViewModel cell) CommitTableCell(box, cell);
    }

    private void OnTableCellKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (sender is not TextBox box || box.DataContext is not TableCellViewModel cell) return;
        if (e.Key == VirtualKey.Enter || e.Key == VirtualKey.Tab)
        {
            e.Handled = true;
            CommitTableCell(box, cell);
            var next = FocusManager.FindNextFocusableElement(
                e.Key == VirtualKey.Tab && IsShiftDown() ? FocusNavigationDirection.Previous
                                                          : FocusNavigationDirection.Next) as Control;
            next?.Focus(FocusState.Programmatic);
        }
    }

    private static bool IsShiftDown()
        => InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift)
            .HasFlag(CoreVirtualKeyStates.Down);

    private void OnAddTableRow(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement element && BlockFromSender(element) is { } block)
            ViewModel.AddTableRow(block.Id);
    }

    private void OnAddTableColumn(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement element && BlockFromSender(element) is { } block)
            ViewModel.AddTableColumn(block.Id);
    }

    private void OnAccelCode(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        ApplyFormatCommand("code");
        args.Handled = true;
    }

    private void OnAccelLink(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        args.Handled = true;
        _ = InsertLinkAsync();
    }

    private void OnLinkButton(object sender, RoutedEventArgs e) => _ = InsertLinkAsync();
    private void OnCodeButton(object sender, RoutedEventArgs e) => ApplyFormatCommand("code");

    private async Task InsertLinkAsync()
    {
        EnsureTextSynced();
        RefreshSelectionFromFocus();
        if (_selectionBlockId.Length == 0) return;
        var input = new TextBox { PlaceholderText = "https://example.com", Header = "Link URL" };
        var dialog = new ContentDialog
        {
            Title = "Insert link",
            Content = input,
            PrimaryButtonText = "Insert",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = EditorRoot.XamlRoot
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        if (string.IsNullOrWhiteSpace(input.Text)) return;
        ViewModel.ApplyLink(_selectionBlockId, _selectionStart, _selectionEnd, input.Text);
        RestoreSelection(Math.Max(0, ViewModel.LastFormatEnd - ViewModel.LastFormatStart));
        SyncToolbarAfterCommand();
    }

    private async void OnExportMarkdown(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        args.Handled = true;
        var markdown = ViewModel.ExportMarkdown();
        var picker = new FileSavePicker();
        picker.FileTypeChoices.Add("Markdown", new List<string> { ".md" });
        picker.SuggestedFileName = string.IsNullOrWhiteSpace(ViewModel.CurrentTitle)
            ? "note.md" : ViewModel.CurrentTitle + ".md";
        if (App.CurrentWindow is MainWindow window)
            WinRT.Interop.InitializeWithWindow.Initialize(picker, new nint(unchecked((long)window.AppWindow.Id.Value)));
        var file = await picker.PickSaveFileAsync();
        if (file is not null)
        {
            await Windows.Storage.FileIO.WriteTextAsync(file, markdown);
            ViewModel.Status = "Exported markdown";
        }
    }

    // ---------- focus management ----------
    private bool _focusRetryPending;

    private void ApplyPendingFocus()
    {
        var id = ViewModel.PendingFocusId;
        if (id.Length == 0) return;
        var target = ViewModel.Blocks.FirstOrDefault(b => b.Id == id);
        var container = target is null ? null : BlocksList.ContainerFromItem(target) as FrameworkElement;
        var box = container is null ? null : FindNamed(container, "BlockTextBox") as TextBox;
        if (box is null && target is not null)
        {
            // Realize the new container now instead of waiting for a later
            // dispatcher pass — otherwise fast typing right after Enter can
            // land before focus has moved to the new block.
            BlocksList.UpdateLayout();
            container = BlocksList.ContainerFromItem(target) as FrameworkElement;
            box = container is null ? null : FindNamed(container, "BlockTextBox") as TextBox;
        }
        if (box is null || (target is not null && !target.IsEditable))
        {
            if (_focusRetries++ > 8)
            {
                ViewModel.ClearFocusRequest();
                _focusRetries = 0;
                _focusRetryPending = false;
                _restoreSelection = false;
                return;
            }
            if (target is not null) BlocksList.ScrollIntoView(target);
            if (_focusRetryPending) return;
            _focusRetryPending = true;
            DispatcherQueue.TryEnqueue(() =>
            {
                _focusRetryPending = false;
                ApplyPendingFocus();
            });
            return;
        }
        _focusRetries = 0;
        target!.IsFocused = true;
        box.Focus(FocusState.Programmatic);
        var rawPosition = ViewModel.PendingFocusPosition;
        var rawAnchor = ViewModel.PendingFocusAnchor;
        var displayPosition = target!.Inline.ToDisplay(rawPosition);
        if (displayPosition < 0 || displayPosition > box.Text.Length) displayPosition = box.Text.Length;
        if (_restoreSelection)
        {
            _restoreSelection = false;
            ApplyReveal(box, target!.Inline.SpanAtRaw(_restoreStart));
            var start = Math.Clamp(target.Inline.ToDisplay(_restoreStart), 0, box.Text.Length);
            var end = Math.Clamp(target.Inline.ToDisplay(_restoreStart + _restoreLength), start, box.Text.Length);
            box.Select(start, end - start);
            _selectionStart = target.Inline.ToRaw(box.SelectionStart);
            _selectionEnd = target.Inline.ToRaw(box.SelectionStart + box.SelectionLength);
            RefreshRendered(box);
            UpdateCaret(box);
            ViewModel.ClearFocusRequest();
            return;
        }
        if (rawAnchor >= 0 && rawAnchor != rawPosition)
        {
            var rawStart = Math.Min(rawAnchor, rawPosition);
            var rawEnd = Math.Max(rawAnchor, rawPosition);
            ApplyReveal(box, target.Inline.SpanAtRaw(rawStart));
            var displayStart = Math.Clamp(target.Inline.ToDisplay(rawStart), 0, box.Text.Length);
            var displayEnd = Math.Clamp(target.Inline.ToDisplay(rawEnd), displayStart, box.Text.Length);
            box.Select(displayStart, displayEnd - displayStart);
            _selectionStart = target.Inline.ToRaw(box.SelectionStart);
            _selectionEnd = target.Inline.ToRaw(box.SelectionStart + box.SelectionLength);
            RefreshRendered(box);
            UpdateCaret(box);
            ViewModel.ClearFocusRequest();
            return;
        }
        box.SelectionStart = displayPosition;
        box.SelectionLength = 0;
        _selectionStart = target.Inline.ToRaw(box.SelectionStart);
        _selectionEnd = target.Inline.ToRaw(box.SelectionStart + box.SelectionLength);
        ApplyReveal(box, target.Inline.SpanAtRaw(_selectionStart));
        RefreshRendered(box);
        UpdateCaret(box);
        ViewModel.ClearFocusRequest();
    }
}
