using System.Runtime.CompilerServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace Templnote.App;

/// <summary>
/// App-wide focus treatment: keyboard focus gets the same subtle background as
/// pointer hover, and never draws a focus rectangle. Selection indicators are
/// left to the control's own selected state.
/// </summary>
public static class FocusVisuals
{
    public static readonly DependencyProperty EnabledProperty =
        DependencyProperty.RegisterAttached(
            "Enabled", typeof(bool), typeof(FocusVisuals),
            new PropertyMetadata(false, OnEnabledChanged));

    public static void SetEnabled(DependencyObject element, bool value)
        => element.SetValue(EnabledProperty, value);

    public static bool GetEnabled(DependencyObject element)
        => (bool)element.GetValue(EnabledProperty);

    private static Brush? HoverBrush
    {
        get
        {
            Application.Current.Resources.TryGetValue("SubtleFillColorSecondaryBrush", out var value);
            return value as Brush;
        }
    }

    private static readonly DependencyProperty OriginalBackgroundProperty =
        DependencyProperty.RegisterAttached("OriginalBackground", typeof(Brush), typeof(FocusVisuals),
            new PropertyMetadata(null));

    private static readonly ConditionalWeakTable<Control, object> Hooked = new();

    private static void OnEnabledChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not Control control || (bool)e.NewValue == false) return;
        if (!Hooked.TryAdd(control, new object())) return;
        control.GotFocus += (_, _) =>
        {
            if (HoverBrush is not { } brush) return;
            if (control.GetValue(OriginalBackgroundProperty) is null)
                control.SetValue(OriginalBackgroundProperty, control.Background);
            control.Background = brush;
        };
        control.LostFocus += (_, _) =>
        {
            if (IsActive(control)) return;
            control.Background = control.GetValue(OriginalBackgroundProperty) as Brush;
            control.ClearValue(OriginalBackgroundProperty);
        };
    }

    private static bool IsActive(Control control)
        => control switch
        {
            Microsoft.UI.Xaml.Controls.ListViewItem item => item.IsSelected,
            Microsoft.UI.Xaml.Controls.NavigationViewItem item => item.IsSelected,
            _ => false
        };
}
