using Silk.NET.Direct2D;
using Silk.NET.Maths;

namespace Templnote.App.Gpu;

/// <summary>
/// Bounded LRU GPU bitmap cache for 256x256 Fluent UI Emoji 3D PNGs.
/// Shares the persistent WIC imaging factory and smooth Direct2D scaling
/// so emojis stay anti-aliased and crisp at any size.
/// </summary>
public sealed unsafe class FluentEmojiCache : IDisposable
{
    private const int MaxEntries = 320;

    private readonly GpuDevice _gpu;
    private readonly WicBitmapLoader _loader;
    private readonly bool _ownsLoader;
    private readonly Dictionary<string, LinkedListNode<CacheEntry>> _lookup = new(StringComparer.OrdinalIgnoreCase);
    private readonly LinkedList<CacheEntry> _lru = new();

    private sealed class CacheEntry
    {
        public required string Key { get; init; }
        public nint BitmapPtr { get; init; }
        public float Width { get; init; }
        public float Height { get; init; }
    }

    internal FluentEmojiCache(GpuDevice gpu, WicBitmapLoader loader)
    {
        _gpu = gpu;
        _loader = loader;
        _ownsLoader = false;
    }

    public FluentEmojiCache(GpuDevice gpu)
    {
        _gpu = gpu;
        _loader = new WicBitmapLoader();
        _ownsLoader = true;
    }

    public bool DrawEmoji(string? glyph, GpuRect rect, float opacity = 1f)
    {
        if (string.IsNullOrWhiteSpace(glyph)) return false;
        if (!FluentEmojiCatalog.TryGetByGlyph(glyph, out var entry) || entry is null)
            return false;

        if (!TryGetBitmap(entry.FullPath, out var bitmap, out var bmpW, out var bmpH))
            return false;

        if (rect.Width <= 0f || rect.Height <= 0f || opacity <= 0.01f) return true;

        float scale = Math.Min(rect.Width / bmpW, rect.Height / bmpH);
        float drawW = bmpW * scale;
        float drawH = bmpH * scale;
        float drawX = rect.X + (rect.Width - drawW) * 0.5f;
        float drawY = rect.Y + (rect.Height - drawH) * 0.5f;

        if (opacity < 0.999f)
        {
            var dest = new Box2D<float>(drawX, drawY, drawX + drawW, drawY + drawH);
            // D2D1_BITMAP_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC = 5 (not exposed by Silk's enum).
            _gpu.Context->DrawBitmap(bitmap, &dest, opacity, (BitmapInterpolationMode)5, null);
            return true;
        }

        WicBitmapLoader.DrawImageSmooth(_gpu, bitmap, drawX, drawY, scale, scale);
        return true;
    }

    private bool TryGetBitmap(string path, out ID2D1Bitmap* bitmap, out float width, out float height)
    {
        bitmap = null;
        width = 0f;
        height = 0f;

        if (_lookup.TryGetValue(path, out var node))
        {
            if (node != _lru.First)
            {
                _lru.Remove(node);
                _lru.AddFirst(node);
            }
            bitmap = (ID2D1Bitmap*)node.Value.BitmapPtr;
            width = node.Value.Width;
            height = node.Value.Height;
            return bitmap is not null && width > 0f && height > 0f;
        }

        if (!File.Exists(path)) return false;

        var loaded = _loader.LoadBitmap(_gpu, path);
        if (loaded is null) return false;
        var size = loaded->GetSize();
        if (size.X <= 0f || size.Y <= 0f)
        {
            loaded->Release();
            return false;
        }

        while (_lookup.Count >= MaxEntries && _lru.Last is { } tail)
        {
            _lru.RemoveLast();
            _lookup.Remove(tail.Value.Key);
            if (tail.Value.BitmapPtr != 0)
                ((ID2D1Bitmap*)tail.Value.BitmapPtr)->Release();
        }

        var cacheEntry = new CacheEntry
        {
            Key = path,
            BitmapPtr = (nint)loaded,
            Width = size.X,
            Height = size.Y
        };
        var newNode = _lru.AddFirst(cacheEntry);
        _lookup[path] = newNode;

        bitmap = loaded;
        width = size.X;
        height = size.Y;
        return true;
    }

    public void Dispose()
    {
        foreach (var entry in _lru)
        {
            if (entry.BitmapPtr != 0)
                ((ID2D1Bitmap*)entry.BitmapPtr)->Release();
        }
        _lru.Clear();
        _lookup.Clear();
        if (_ownsLoader)
            _loader.Dispose();
    }
}
