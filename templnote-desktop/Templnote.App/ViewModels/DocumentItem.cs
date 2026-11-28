using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Windows.UI.Text;
using Templnote.Core;
using Templnote.Engine;
using Templnote.Sync;
using HtmlToMarkdownConverter = Templnote.Core.HtmlToMarkdown;
using Templnote.Plugins;

namespace Templnote.App.ViewModels;

public sealed class DocumentItem
{
    public string Path { get; set; } = string.Empty;
    public string Title => System.IO.Path.GetFileNameWithoutExtension(Path);
    public string Modified => File.Exists(Path) ? File.GetLastWriteTime(Path).ToString("g") : string.Empty;
}
