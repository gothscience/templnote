using Microsoft.UI.Input;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Navigation;
using Templnote.Core;
using Windows.System;
using Windows.UI.Core;

namespace Templnote.App.Views;

public sealed partial class EditorPage : Page
{
    private const VirtualKey OemBackslashKey = (VirtualKey)220;

    public EditorPage()
    {
        InitializeComponent();
        NavigationCacheMode = NavigationCacheMode.Required;
        SplitHost.Bind(App.ViewModel.Workspace);
    }

    private void OnCloseTabAccelerator(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        var ws = App.ViewModel.Workspace;
        if (ws.ActivePane.ActiveTab is { } tab)
        {
            ws.CloseTab(ws.ActivePane, tab);
            args.Handled = true;
        }
    }

    private void OnPreviewKeyDown(object sender, KeyRoutedEventArgs e)
    {
        var ctrl = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Control)
            .HasFlag(CoreVirtualKeyStates.Down);
        if (!ctrl) return;

        var shift = InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift)
            .HasFlag(CoreVirtualKeyStates.Down);

        if (e.Key == OemBackslashKey)
        {
            var ws = App.ViewModel.Workspace;
            ws.SplitPane(ws.ActivePane, shift ? SplitOrientation.Horizontal : SplitOrientation.Vertical);
            e.Handled = true;
        }
        else if (e.Key == VirtualKey.Tab)
        {
            App.ViewModel.Workspace.CycleTab(shift ? -1 : 1);
            e.Handled = true;
        }
    }
}
