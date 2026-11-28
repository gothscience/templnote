using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Media.Imaging;

namespace Templnote.App;

public sealed class BoolToVisibilityConverter : IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, string language)
        => value is bool b && b ? Visibility.Visible : Visibility.Collapsed;

    public object ConvertBack(object value, Type targetType, object parameter, string language)
        => value is Visibility visibility && visibility == Visibility.Visible;
}

/// <summary>Same as BoolToVisibilityConverter but inverted — used for
/// empty-state prompts and non-editable block placeholders.</summary>
public sealed class InvertedBoolToVisibilityConverter : IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, string language)
        => value is bool b && b ? Visibility.Collapsed : Visibility.Visible;

    public object ConvertBack(object value, Type targetType, object parameter, string language)
        => value is Visibility visibility && visibility != Visibility.Visible;
}

public sealed class StringToImageSourceConverter : IValueConverter
{
    public object? Convert(object value, Type targetType, object parameter, string language)
    {
        if (value is not string path || string.IsNullOrWhiteSpace(path)) return null;
        try
        {
            return Uri.TryCreate(path, UriKind.Absolute, out var absolute)
                ? new BitmapImage(absolute)
                : new BitmapImage(new Uri(path, UriKind.RelativeOrAbsolute));
        }
        catch { return null; }
    }

    public object ConvertBack(object value, Type targetType, object parameter, string language)
        => (value as BitmapImage)?.UriSource.OriginalString ?? string.Empty;
}

