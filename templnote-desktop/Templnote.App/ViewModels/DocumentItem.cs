namespace Templnote.App.ViewModels;

public sealed class DocumentItem
{
    public string Path { get; set; } = string.Empty;
    public string Title => System.IO.Path.GetFileNameWithoutExtension(Path);
}
