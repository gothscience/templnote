using Silk.NET.Direct2D;
using Silk.NET.Maths;

namespace Templnote.App.Gpu;

/// <summary>
/// Loads and caches the user's wallpaper image via Windows Imaging Component (WIC)
/// into an ID2D1Bitmap for hardware-accelerated UniformToFill rendering.
/// </summary>
public sealed unsafe class WallpaperCache : IDisposable
{
    private const int MaxEntries = 32;
    private readonly GpuDevice _gpu;
    private readonly WicBitmapLoader _wicLoader = new();
    private FluentEmojiCache? _emojis;
    private readonly Dictionary<string, (nint BitmapPtr, float Width, float Height, LinkedListNode<string> LruNode)> _cache = new(StringComparer.OrdinalIgnoreCase);
    private readonly LinkedList<string> _lruOrder = new();
    private readonly HashSet<string> _pendingDownloads = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _failedDownloads = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string> _remoteToLocal = new(StringComparer.OrdinalIgnoreCase);
    private static readonly HttpClient RemoteHttp = CreateRemoteHttp();

    private static HttpClient CreateRemoteHttp()
    {
        var client = new HttpClient(Templnote.Plugins.NetworkPolicy.CreateSafeHttpHandler())
        {
            Timeout = TimeSpan.FromSeconds(10),
            MaxResponseContentBufferSize = 25 * 1024 * 1024
        };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 Templnote/1.0");
        return client;
    }

    public bool IsRemotePending(string? path)
    {
        if (string.IsNullOrWhiteSpace(path)) return false;
        lock (_pendingDownloads)
            return _pendingDownloads.Contains(path) && !_remoteToLocal.ContainsKey(path) && !_failedDownloads.Contains(path);
    }

    public bool IsRemoteFailed(string? path)
    {
        if (string.IsNullOrWhiteSpace(path)) return false;
        lock (_pendingDownloads)
            return _failedDownloads.Contains(path);
    }

    public WallpaperCache(GpuDevice gpu) => _gpu = gpu;

    public FluentEmojiCache Emojis => _emojis ??= new FluentEmojiCache(_gpu, _wicLoader);

    private bool TryGetBitmap(string? path, out ID2D1Bitmap* bitmap, out float bmpW, out float bmpH)
    {
        bitmap = null;
        bmpW = 0;
        bmpH = 0;
        if (string.IsNullOrWhiteSpace(path)) return false;

        if (path.StartsWith("http://", StringComparison.OrdinalIgnoreCase) ||
            path.StartsWith("https://", StringComparison.OrdinalIgnoreCase))
        {
            string? cachedLocal;
            lock (_pendingDownloads)
                _remoteToLocal.TryGetValue(path, out cachedLocal);
            if (cachedLocal is not null && File.Exists(cachedLocal))
            {
                path = cachedLocal;
            }
            else
            {
                StartRemoteDownload(path);
                return false;
            }
        }

        if (!File.Exists(path)) return false;
        if (_cache.TryGetValue(path, out var entry))
        {
            _lruOrder.Remove(entry.LruNode);
            _lruOrder.AddLast(entry.LruNode);
            bitmap = (ID2D1Bitmap*)entry.BitmapPtr;
            bmpW = entry.Width;
            bmpH = entry.Height;
            return bitmap is not null && bmpW > 0 && bmpH > 0;
        }
        while (_cache.Count >= MaxEntries && _lruOrder.First is { } oldest)
        {
            _lruOrder.RemoveFirst();
            if (_cache.Remove(oldest.Value, out var evicted) && evicted.BitmapPtr != 0)
                ((ID2D1Bitmap*)evicted.BitmapPtr)->Release();
        }
        var loaded = _wicLoader.LoadBitmap(_gpu, path);
        if (loaded is null) return false;
        var size = loaded->GetSize();
        var node = _lruOrder.AddLast(path);
        _cache[path] = ((nint)loaded, size.X, size.Y, node);
        bitmap = loaded;
        bmpW = size.X;
        bmpH = size.Y;
        return bmpW > 0 && bmpH > 0;
    }

    public void DrawThumbnail(string? path, GpuRect rect, float opacity = 1f)
    {
        if (!TryGetBitmap(path, out var bitmap, out _, out _)) return;
        var dest = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
        _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, null);
    }

    public bool DrawImageFit(string? path, GpuRect rect, float opacity = 1f)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return false;
        float scale = Math.Min(rect.Width / bmpW, rect.Height / bmpH);
        float drawW = bmpW * scale;
        float drawH = bmpH * scale;
        float drawX = rect.X + (rect.Width - drawW) * 0.5f;
        float drawY = rect.Y + (rect.Height - drawH) * 0.5f;
        var dest = new Box2D<float>(drawX, drawY, drawX + drawW, drawY + drawH);
        _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, null);
        return true;
    }

    public bool DrawCover(string? path, GpuRect rect, float offsetY = 0.5f, float opacity = 1f)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return false;
        if (rect.Width <= 0f || rect.Height <= 0f) return false;
        float scale = Math.Max(rect.Width / bmpW, rect.Height / bmpH);
        float srcW = rect.Width / scale;
        float srcH = rect.Height / scale;
        float srcX = Math.Max(0f, (bmpW - srcW) * 0.5f);
        float srcY = Math.Clamp((bmpH - srcH) * Math.Clamp(offsetY, 0f, 1f), 0f, Math.Max(0f, bmpH - srcH));
        var src = new Box2D<float>(srcX, srcY, srcX + srcW, srcY + srcH);

        if (opacity < 0.999f)
        {
            var dest = new Box2D<float>(rect.X, rect.Y, rect.X + rect.Width, rect.Y + rect.Height);
            _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, &src);
            return true;
        }

        var targetOffset = new Vector2D<float>(0f, 0f);
        WicBitmapLoader.DrawImageSmooth(_gpu, bitmap, rect.X, rect.Y, scale, scale, &src, &targetOffset);
        return true;
    }

    public void Draw(string? path, float width, float height, float opacity = 0.85f)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return;

        // UniformToFill
        var scale = Math.Max(width / bmpW, height / bmpH);
        var drawW = bmpW * scale;
        var drawH = bmpH * scale;
        var dx = (width - drawW) * 0.5f;
        var dy = (height - drawH) * 0.5f;

        var dest = new Box2D<float>(dx, dy, dx + drawW, dy + drawH);
        var src = new Box2D<float>(0, 0, bmpW, bmpH);
        _gpu.Context->DrawBitmap(bitmap, &dest, opacity, BitmapInterpolationMode.Linear, &src);
    }

    public (float Width, float Height) DrawAt(string? path, GpuRect bounds)
    {
        if (!TryGetBitmap(path, out var bitmap, out var bmpW, out var bmpH)) return (0, 0);
        var aspect = bmpH / bmpW;
        var drawW = bounds.Width;
        var drawH = drawW * aspect;
        var scaleX = drawW / bmpW;
        var scaleY = drawH / bmpH;
        WicBitmapLoader.DrawImageSmooth(_gpu, bitmap, bounds.X, bounds.Y, scaleX, scaleY);
        return (drawW, drawH);
    }

    private void StartRemoteDownload(string url)
    {
        lock (_pendingDownloads)
        {
            if (_failedDownloads.Contains(url) || !_pendingDownloads.Add(url)) return;
        }
        _ = MediaAsyncHelpers.DownloadRemoteAsync(url, RemoteHttp, _pendingDownloads, _failedDownloads, _remoteToLocal);
    }

    private void Clear()
    {
        foreach (var entry in _cache.Values)
            if (entry.BitmapPtr != 0) ((ID2D1Bitmap*)entry.BitmapPtr)->Release();
        _cache.Clear();
        _lruOrder.Clear();
    }

    public void Dispose()
    {
        Clear();
        _emojis?.Dispose();
        _emojis = null;
        _wicLoader.Dispose();
    }
}

internal static class MediaAsyncHelpers
{
    public static async Task DownloadRemoteAsync(
        string url,
        HttpClient http,
        HashSet<string> pendingDownloads,
        HashSet<string> failedDownloads,
        Dictionary<string, string> remoteToLocal)
    {
        try
        {
            if (!Templnote.Plugins.NetworkPolicy.IsAllowedFetch(url))
                throw new InvalidOperationException("Blocked remote image URL.");
            var cacheDir = Path.Combine(Templnote.Engine.AppPaths.ConfigDirectory(), "image-cache");
            Directory.CreateDirectory(cacheDir);
            var hash = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(url)))[..16];
            var localPath = Path.Combine(cacheDir, hash + ".img");
            if (!File.Exists(localPath))
            {
                var bytes = await http.GetByteArrayAsync(url);
                if (bytes.Length > 0 && bytes.Length <= 25 * 1024 * 1024)
                {
                    await File.WriteAllBytesAsync(localPath, bytes);
                    TrimDiskCache(cacheDir, 128L * 1024 * 1024);
                }
            }
            if (File.Exists(localPath))
            {
                lock (pendingDownloads)
                {
                    if (remoteToLocal.Count >= 512)
                        remoteToLocal.Remove(remoteToLocal.Keys.First());
                    remoteToLocal[url] = localPath;
                    pendingDownloads.Remove(url);
                    failedDownloads.Remove(url);
                }
                Program.Motion.RequestFrame();
                return;
            }
        }
        catch { }
        lock (pendingDownloads)
        {
            pendingDownloads.Remove(url);
            if (failedDownloads.Count >= 512)
                failedDownloads.Remove(failedDownloads.First());
            failedDownloads.Add(url);
        }
        Program.Motion.RequestFrame();
    }

    private static void TrimDiskCache(string directory, long maxBytes)
    {
        try
        {
            var files = new DirectoryInfo(directory).EnumerateFiles("*.img")
                .OrderBy(f => f.LastAccessTimeUtc).ToList();
            var total = files.Sum(f => f.Length);
            foreach (var file in files)
            {
                if (total <= maxBytes) break;
                try { total -= file.Length; file.Delete(); } catch { }
            }
        }
        catch { }
    }

    public static async Task FetchAndApplyBookmarkAsync(
        Templnote.App.ViewModels.DocumentSessionViewModel doc,
        string blockId,
        string url,
        SynchronizationContext? uiCtx)
    {
        var meta = await Templnote.Core.MediaAssetHelper.FetchBookmarkMetadataAsync(url);
        void ApplyMeta()
        {
            doc.SetBlockMetadata(blockId, "title", meta.Title);
            if (!string.IsNullOrEmpty(meta.Description))
                doc.SetBlockMetadata(blockId, "description", meta.Description);
            if (!string.IsNullOrEmpty(meta.ImageUrl))
                doc.SetBlockMetadata(blockId, "thumbnail", meta.ImageUrl);
            Program.Motion.RequestFrame();
        }
        if (uiCtx is not null) uiCtx.Post(_ => ApplyMeta(), null);
        else ApplyMeta();
    }
}
