using System.Diagnostics;
using System.Text.RegularExpressions;
using Templnote.App.Gpu;
using Templnote.App.Ui;
using Templnote.App.ViewModels;
using Templnote.Engine;

namespace Templnote.App.Views;

/// <summary>
/// Physics-based animated graph view with three visual styles:
/// Topographical (default), Constellation, and Tree.
/// </summary>
public sealed class GraphView
{
    private sealed class GraphNode
    {
        public required DocumentItem Doc { get; init; }
        public float X;
        public float Y;
        public float Vx;
        public float Vy;
        public float FloatX;
        public float FloatY;
        public float HoverAmount;
        public float Radius = 3f;
        public int Degree;
        public int ContentLength;
        public float Phase;
        public GpuColor? GroupColor;
    }

    private static readonly GpuColor[] GroupPalette =
    [
        GpuColor.FromHex(0xF97316, 1f), // Orange
        GpuColor.FromHex(0x10B981, 1f), // Emerald
        GpuColor.FromHex(0xEC4899, 1f), // Pink
        GpuColor.FromHex(0x8B5CF6, 1f), // Violet
        GpuColor.FromHex(0x06B6D4, 1f), // Cyan
        GpuColor.FromHex(0xEAB308, 1f)  // Amber
    ];

    private sealed class GraphEdge
    {
        public required int A;
        public required int B;
        public float PulseOffset;
    }

    private static readonly Regex WikiLinkRegex = new(@"\[\[([^\]|#]+)(?:[|#][^\]]*)?\]\]", RegexOptions.Compiled);
    private static readonly Regex MdLinkRegex = new(@"\[[^\]]+\]\(([^)#]+\.md)\)", RegexOptions.Compiled | RegexOptions.IgnoreCase);

    private readonly List<GraphNode> _nodes = [];
    private readonly List<GraphEdge> _edges = [];
    private readonly List<(float X, float Y, float Size, float Alpha)> _stars = [];
    private readonly List<(GpuRect Rect, Action OnClick)> _hudTargets = [];

    private string _lastDocSignature = string.Empty;
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private double _lastTime;
    private float _alpha = 1f;

    // Camera
    private float _camX;
    private float _camY;
    private float _zoom = 1f;
    private GpuRect _lastRect;

    // Interaction
    private int _hoveredIndex = -1;
    private int _draggedIndex = -1;
    private bool _isPanning;
    private bool _isDraggingSlider;
    private GpuRect _gravitySliderTrack;
    private float _centerGravity = 0f;
    private Templnote.Core.Preferences? _prefs;
    private float _downX;
    private float _downY;
    private float _lastPointerX;
    private float _lastPointerY;
    private bool _pointerMoved;

    public GraphView()
    {
        var rng = new Random(42);
        for (int i = 0; i < 90; i++)
        {
            _stars.Add((
                (float)(rng.NextDouble() * 2400 - 1200),
                (float)(rng.NextDouble() * 1600 - 800),
                (float)(0.8 + rng.NextDouble() * 1.6),
                (float)(0.15 + rng.NextDouble() * 0.45)
            ));
        }
    }

    public void Render(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme)
    {
        _lastRect = rect;
        _hudTargets.Clear();
        _prefs = vm.Preferences;
        _centerGravity = vm.Preferences.GraphCenterGravity;
        SyncDocuments(vm.Documents);

        var now = _clock.Elapsed.TotalSeconds;
        var dt = _lastTime <= 0 ? 0.016f : (float)Math.Clamp(now - _lastTime, 0.001, 0.02);
        _lastTime = now;

        var reduceMotion = vm.Preferences.ReduceMotion;
        bool settling = StepPhysics(dt, (float)now, reduceMotion);
        if (settling || _draggedIndex >= 0)
            Program.Motion.RequestFrame();

        GpuDraw.FillRoundedRect(gpu, rect, 6f, theme.GetPageSurfaceBackground(Templnote.Core.Preferences.Instance.PageSurfaceOpacity));
        GpuDraw.PushClip(gpu, rect);

        var style = vm.Preferences.GraphViewStyle;
        var cx = rect.X + rect.Width * 0.5f;
        var cy = rect.Y + rect.Height * 0.5f;

        // 1. Background layer
        switch (style)
        {
            case "Constellation":
                DrawConstellationBackground(gpu, rect, cx, cy, theme, (float)now, reduceMotion);
                break;
            case "Tree":
                DrawTreeBackground(gpu, cx, cy, theme);
                break;
            default:
                DrawTopographicalBackground(gpu, rect, cx, cy, theme);
                break;
        }

        // 2. Edges
        DrawEdges(gpu, cx, cy, theme, style, (float)now, reduceMotion);

        // 3. Nodes
        DrawNodes(gpu, cache, cx, cy, theme, style);

        GpuDraw.PopClip(gpu);

        // 4. Floating HUD
        DrawHud(gpu, cache, vm, rect, theme, style);
    }

    public void InvalidateDocuments() => _lastDocSignature = string.Empty;

    private void SyncDocuments(IReadOnlyList<DocumentItem> docs)
    {
        var hc = new HashCode();
        hc.Add(docs.Count);
        for (int i = 0; i < docs.Count; i++)
        {
            hc.Add(docs[i].Path, StringComparer.OrdinalIgnoreCase);
            hc.Add(docs[i].Title, StringComparer.OrdinalIgnoreCase);
            try
            {
                var info = new FileInfo(docs[i].Path);
                hc.Add(info.Exists ? info.LastWriteTimeUtc.Ticks : 0L);
                hc.Add(info.Exists ? info.Length : 0L);
            }
            catch { hc.Add(0L); hc.Add(0L); }
        }
        var sig = hc.ToHashCode().ToString();
        if (sig == _lastDocSignature) return;
        _lastDocSignature = sig;

        _nodes.Clear();
        _edges.Clear();
        _hoveredIndex = -1;
        _draggedIndex = -1;

        var byTitle = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        var byFile = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);

        var docsRoot = Path.GetFullPath(AppPaths.DocumentsDirectory());
        var folderColors = new Dictionary<string, GpuColor>(StringComparer.OrdinalIgnoreCase);

        for (int i = 0; i < docs.Count; i++)
        {
            float angle = i * 2.399963f; // Golden angle
            float r = 42f * MathF.Sqrt(i + 1);
            float x = r * MathF.Cos(angle);
            float y = r * MathF.Sin(angle);

            GpuColor? groupColor = null;
            var dir = Path.GetDirectoryName(Path.GetFullPath(docs[i].Path));
            if (!string.IsNullOrEmpty(dir) && !string.Equals(dir, docsRoot, StringComparison.OrdinalIgnoreCase))
            {
                var folderName = Path.GetFileName(dir);
                if (!folderColors.TryGetValue(folderName, out var c))
                {
                    c = GroupPalette[folderColors.Count % GroupPalette.Length];
                    folderColors[folderName] = c;
                }
                groupColor = c;
            }

            _nodes.Add(new GraphNode
            {
                Doc = docs[i],
                X = x,
                Y = y,
                Phase = i * 0.73f,
                GroupColor = groupColor
            });

            var title = docs[i].Title;
            if (!string.IsNullOrWhiteSpace(title))
                byTitle.TryAdd(title, i);
            var fileName = Path.GetFileName(docs[i].Path);
            if (!string.IsNullOrWhiteSpace(fileName))
                byFile.TryAdd(fileName, i);
        }

        var edgeSet = new HashSet<(int, int)>();
        for (int i = 0; i < docs.Count; i++)
        {
            string content;
            try
            {
                var fileInfo = new FileInfo(docs[i].Path);
                if (!fileInfo.Exists || fileInfo.Length > 16 * 1024 * 1024) continue;
                content = File.ReadAllText(docs[i].Path);
                _nodes[i].ContentLength = content.Length;
            }
            catch
            {
                continue;
            }

            void AddLinkTarget(string target)
            {
                target = target.Trim();
                int targetIdx = -1;
                if (byTitle.TryGetValue(target, out var idx1))
                    targetIdx = idx1;
                else if (byFile.TryGetValue(Path.GetFileName(target), out var idx2))
                    targetIdx = idx2;

                if (targetIdx >= 0 && targetIdx != i)
                {
                    var key = i < targetIdx ? (i, targetIdx) : (targetIdx, i);
                    if (edgeSet.Add(key))
                    {
                        _edges.Add(new GraphEdge { A = i, B = targetIdx, PulseOffset = (i * 0.37f) % 1f });
                        _nodes[i].Degree++;
                        _nodes[targetIdx].Degree++;
                    }
                }
            }

            foreach (Match m in WikiLinkRegex.Matches(content))
                AddLinkTarget(m.Groups[1].Value);

            foreach (Match m in MdLinkRegex.Matches(content))
                AddLinkTarget(m.Groups[1].Value);
        }

        foreach (var n in _nodes)
            n.Radius = 2.6f + MathF.Min(4.2f, MathF.Log2(1f + n.ContentLength / 180f) * 1.15f);

        _alpha = 1f;
        // Pre-warm layout silently so clusters separate into calm islands before first render
        for (int s = 0; s < Math.Min(24, 140); s++)
            StepPhysics(0.016f, 0f, true);
        _alpha = 0.08f;

        if (_lastRect.Width > 0 && _lastRect.Height > 0)
            FitCamera();
    }

    private bool StepPhysics(float dt, float time, bool reduceMotion)
    {
        int count = _nodes.Count;
        if (count == 0) return false;

        const float repulsion = 18000f;
        const float restLength = 130f;
        const float springK = 2.2f;
        float centerGravity = _centerGravity;
        const float maxSpeed = 14f;
        float damping = MathF.Exp(-6.0f * dt);

        if (_draggedIndex >= 0)
            _alpha = MathF.Max(_alpha, 0.35f);
        else
            _alpha *= MathF.Exp(-1.4f * dt);

        if (_alpha > 0.005f)
        {
            // Pairwise repulsion (softened core prevents numerical explosion)
            foreach (var (i, j) in NearbyNodePairs(320f))
            {
                    float dx = _nodes[j].X - _nodes[i].X;
                    float dy = _nodes[j].Y - _nodes[i].Y;
                    float distSq = dx * dx + dy * dy + 600f;
                    float dist = MathF.Sqrt(distSq);
                    float force = (repulsion / distSq) * _alpha;
                    float fx = (dx / dist) * force * dt;
                    float fy = (dy / dist) * force * dt;

                    if (i != _draggedIndex) { _nodes[i].Vx -= fx; _nodes[i].Vy -= fy; }
                    if (j != _draggedIndex) { _nodes[j].Vx += fx; _nodes[j].Vy += fy; }
            }

            // Spring attraction along edges
            foreach (var e in _edges)
            {
                var a = _nodes[e.A];
                var b = _nodes[e.B];
                float dx = b.X - a.X;
                float dy = b.Y - a.Y;
                float dist = MathF.Max(1f, MathF.Sqrt(dx * dx + dy * dy));
                float force = (dist - restLength) * springK * _alpha * dt;
                float fx = (dx / dist) * force;
                float fy = (dy / dist) * force;

                if (e.A != _draggedIndex) { a.Vx += fx; a.Vy += fy; }
                if (e.B != _draggedIndex) { b.Vx -= fx; b.Vy -= fy; }
            }
        }

        // Center gravity + smooth zero-G floating + hover easing + integration
        float maxSpeedSq = 0f;
        bool hoverAnimating = false;
        float hoverBlend = reduceMotion ? 1f : 1f - MathF.Exp(-5.5f * dt);
        for (int i = 0; i < count; i++)
        {
            var n = _nodes[i];
            float targetHover = i == _hoveredIndex ? 1f : 0f;
            n.HoverAmount += (targetHover - n.HoverAmount) * hoverBlend;
            if (MathF.Abs(targetHover - n.HoverAmount) > 0.005f)
                hoverAnimating = true;
            else
                n.HoverAmount = targetHover;

            if (!reduceMotion)
            {
                n.FloatX = MathF.Sin(time * 0.65f + n.Phase) * 1.4f;
                n.FloatY = MathF.Cos(time * 0.50f + n.Phase * 1.3f) * 1.2f;
            }
            else
            {
                n.FloatX = 0f;
                n.FloatY = 0f;
            }

            if (i == _draggedIndex) continue;

            if (_alpha > 0.005f)
            {
                n.Vx -= n.X * centerGravity * _alpha * dt;
                n.Vy -= n.Y * centerGravity * _alpha * dt;
            }
            n.Vx *= damping;
            n.Vy *= damping;

            float speedSq = n.Vx * n.Vx + n.Vy * n.Vy;
            if (speedSq > maxSpeed * maxSpeed)
            {
                float scale = maxSpeed / MathF.Sqrt(speedSq);
                n.Vx *= scale;
                n.Vy *= scale;
                speedSq = maxSpeed * maxSpeed;
            }

            n.X += n.Vx * dt * 60f;
            n.Y += n.Vy * dt * 60f;

            // Keep nodes bounded when center gravity is negative
            float rSq = n.X * n.X + n.Y * n.Y;
            if (rSq > 2500f * 2500f)
            {
                float rScale = 2500f / MathF.Sqrt(rSq);
                n.X *= rScale;
                n.Y *= rScale;
                n.Vx *= 0.2f;
                n.Vy *= 0.2f;
            }

            if (speedSq > maxSpeedSq) maxSpeedSq = speedSq;
        }

        // Collision separation so dots never overlap in normal state
        foreach (var (i, j) in NearbyNodePairs(64f))
        {
                var a = _nodes[i];
                var b = _nodes[j];
                float dx = b.X - a.X;
                float dy = b.Y - a.Y;
                float minDist = a.Radius + b.Radius + 16f;
                float distSq = dx * dx + dy * dy;
                if (distSq < minDist * minDist)
                {
                    float dist = MathF.Max(0.1f, MathF.Sqrt(distSq));
                    float overlap = (minDist - dist) * 0.5f;
                    float nx = dx / dist;
                    float ny = dy / dist;
                    if (i != _draggedIndex) { a.X -= nx * overlap; a.Y -= ny * overlap; }
                    if (j != _draggedIndex) { b.X += nx * overlap; b.Y += ny * overlap; }
                }
        }

        return maxSpeedSq > 0.0004f || hoverAnimating;
    }

    private IEnumerable<(int A, int B)> NearbyNodePairs(float cellSize)
    {
        var cells = new Dictionary<(int X, int Y), List<int>>();
        for (var i = 0; i < _nodes.Count; ++i)
        {
            var n = _nodes[i];
            var key = ((int)MathF.Floor(n.X / cellSize), (int)MathF.Floor(n.Y / cellSize));
            if (!cells.TryGetValue(key, out var list)) cells[key] = list = new List<int>();
            list.Add(i);
        }
        var pairs = new HashSet<(int, int)>();
        foreach (var (key, ids) in cells)
        {
            for (var ox = -1; ox <= 1; ++ox)
            for (var oy = -1; oy <= 1; ++oy)
            {
                if (!cells.TryGetValue((key.Item1 + ox, key.Item2 + oy), out var other)) continue;
                foreach (var a in ids)
                foreach (var b in other)
                    if (a < b) pairs.Add((a, b));
            }
        }
        return pairs;
    }

    private (float Sx, float Sy) WorldToScreen(float wx, float wy, float cx, float cy) =>
        (cx + (wx - _camX) * _zoom, cy + (wy - _camY) * _zoom);

    private (float Wx, float Wy) ScreenToWorld(float sx, float sy, float cx, float cy) =>
        ((sx - cx) / _zoom + _camX, (sy - cy) / _zoom + _camY);

    private void DrawTopographicalBackground(GpuDevice gpu, GpuRect rect, float cx, float cy, ThemePalette theme)
    {
        // Architectural dot grid
        float step = 36f * _zoom;
        if (step >= 14f)
        {
            float ox = (cx - _camX * _zoom) % step;
            float oy = (cy - _camY * _zoom) % step;
            var dotColor = new GpuColor(theme.TextMuted.R, theme.TextMuted.G, theme.TextMuted.B, 0.22f);
            for (float x = rect.X + ox; x < rect.X + rect.Width; x += step)
            {
                if (x < rect.X) continue;
                for (float y = rect.Y + oy; y < rect.Y + rect.Height; y += step)
                {
                    if (y < rect.Y) continue;
                    GpuDraw.FillCircle(gpu, x, y, 1f, dotColor);
                }
            }
        }

        // Elevation contour rings around nodes
        var ringColor = new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, 0.08f);
        foreach (var n in _nodes)
        {
            var (sx, sy) = WorldToScreen(n.X, n.Y, cx, cy);
            int rings = 2 + Math.Min(3, n.Degree);
            for (int r = 1; r <= rings; r++)
            {
                float rad = (n.Radius + r * 18f) * _zoom;
                GpuDraw.DrawCircle(gpu, sx, sy, rad, ringColor, 1f);
            }
        }
    }

    private void DrawConstellationBackground(GpuDevice gpu, GpuRect rect, float cx, float cy, ThemePalette theme, float time, bool reduceMotion)
    {
        // Parallax starfield
        foreach (var (sx0, sy0, size, alpha) in _stars)
        {
            float px = cx + (sx0 - _camX * 0.25f) * (0.6f + _zoom * 0.4f);
            float py = cy + (sy0 - _camY * 0.25f) * (0.6f + _zoom * 0.4f);
            if (px < rect.X || px > rect.X + rect.Width || py < rect.Y || py > rect.Y + rect.Height) continue;
            float twinkle = reduceMotion ? 1f : 0.75f + 0.25f * MathF.Sin(time * 2f + sx0);
            GpuDraw.FillCircle(gpu, px, py, size, new GpuColor(theme.TextSecondary.R, theme.TextSecondary.G, theme.TextSecondary.B, alpha * twinkle));
        }
    }

    private void DrawTreeBackground(GpuDevice gpu, float cx, float cy, ThemePalette theme)
    {
        // Subtle radial guide rings from graph center
        var (ox, oy) = WorldToScreen(0f, 0f, cx, cy);
        var guide = new GpuColor(theme.Border.R, theme.Border.G, theme.Border.B, 0.25f);
        for (int i = 1; i <= 4; i++)
            GpuDraw.DrawCircle(gpu, ox, oy, i * 110f * _zoom, guide, 0.8f);
    }

    private void DrawEdges(GpuDevice gpu, float cx, float cy, ThemePalette theme, string style, float time, bool reduceMotion)
    {
        bool hasHover = _hoveredIndex >= 0;
        foreach (var e in _edges)
        {
            var a = _nodes[e.A];
            var b = _nodes[e.B];
            var (ax, ay) = WorldToScreen(a.X + a.FloatX, a.Y + a.FloatY, cx, cy);
            var (bx, by) = WorldToScreen(b.X + b.FloatX, b.Y + b.FloatY, cx, cy);

            bool connectedToHover = hasHover && (e.A == _hoveredIndex || e.B == _hoveredIndex);
            float alpha = !hasHover ? 0.62f : (connectedToHover ? 0.95f : 0.30f);
            var edgeColor = connectedToHover
                ? new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, alpha)
                : new GpuColor(theme.TextSecondary.R, theme.TextSecondary.G, theme.TextSecondary.B, alpha);

            if (style == "Constellation")
            {
                GpuDraw.DrawLine(gpu, ax, ay, bx, by, edgeColor, connectedToHover ? 1.5f : 0.85f);
            }
            else
            {
                // Curved Bezier for Topographical & Tree
                float mx = (ax + bx) * 0.5f;
                float my = (ay + by) * 0.5f;
                float dx = bx - ax;
                float dy = by - ay;
                float curve = style == "Tree" ? 0.22f : 0.14f;
                float cx1 = mx - dy * curve;
                float cy1 = my + dx * curve;
                GpuDraw.DrawBezier(gpu, ax, ay, cx1, cy1, cx1, cy1, bx, by, edgeColor, connectedToHover ? 1.5f : 0.85f);
            }

            // Animated pulse along edge
            if (!reduceMotion && (!hasHover || connectedToHover))
            {
                float t = (time * 0.45f + e.PulseOffset) % 1f;
                float px = ax + (bx - ax) * t;
                float py = ay + (by - ay) * t;
                GpuDraw.FillCircle(gpu, px, py, connectedToHover ? 2.6f : 1.8f,
                    new GpuColor(theme.Accent.R, theme.Accent.G, theme.Accent.B, connectedToHover ? 0.95f : 0.55f));
            }
        }
    }

    private readonly HashSet<int> _hoverNeighbors = new();

    private void DrawNodes(GpuDevice gpu, TextLayoutCache cache, float cx, float cy, ThemePalette theme, string style)
    {
        bool hasHover = _hoveredIndex >= 0;
        _hoverNeighbors.Clear();
        if (hasHover)
        {
            _hoverNeighbors.Add(_hoveredIndex);
            foreach (var e in _edges)
            {
                if (e.A == _hoveredIndex) _hoverNeighbors.Add(e.B);
                else if (e.B == _hoveredIndex) _hoverNeighbors.Add(e.A);
            }
        }

        for (int i = 0; i < _nodes.Count; i++)
        {
            var n = _nodes[i];
            var (sx, sy) = WorldToScreen(n.X + n.FloatX, n.Y + n.FloatY, cx, cy);
            float r = n.Radius * _zoom;
            bool isNeighbor = hasHover && _hoverNeighbors.Contains(i);
            float dim = !hasHover || isNeighbor ? 1f : 0.22f;

            var nodeBase = n.GroupColor ?? theme.Accent;
            float h = n.HoverAmount;

            float baseAlpha = dim + (1f - dim) * h;
            var fill = new GpuColor(
                nodeBase.R + (1f - nodeBase.R) * h,
                nodeBase.G + (1f - nodeBase.G) * h,
                nodeBase.B + (1f - nodeBase.B) * h,
                baseAlpha);
            GpuDraw.FillCircle(gpu, sx, sy, r + 1.5f * h * _zoom, fill);

            if (style == "Topographical" || h > 0.01f)
            {
                float ringAlpha = style == "Topographical" ? 0.4f * dim + 0.35f * h : 0.65f * h;
                GpuDraw.DrawCircle(gpu, sx, sy, r + (2.5f + 1.5f * h) * _zoom,
                    new GpuColor(nodeBase.R, nodeBase.G, nodeBase.B, MathF.Min(1f, ringAlpha)), 1f);
            }

            if (h > 0.02f)
            {
                float slideX = (1f - h) * 6f;
                var labelColor = new GpuColor(theme.TextPrimary.R, theme.TextPrimary.G, theme.TextPrimary.B, h);
                GpuDraw.DrawText(gpu, cache, n.Doc.Title,
                    new GpuRect(sx + r + 8f + slideX, sy - 9f, 180f, 18f),
                    labelColor, 12f, bold: true);
            }
        }
    }

    private void DrawHud(GpuDevice gpu, TextLayoutCache cache, MainViewModel vm, GpuRect rect, ThemePalette theme, string style)
    {
        // Top-left info pill
        var infoPill = new GpuRect(rect.X + 16f, rect.Y + 14f, 180f, 28f);
        GpuDraw.FillRoundedRect(gpu, infoPill, 8f, new GpuColor(theme.TabActiveBackground.R, theme.TabActiveBackground.G, theme.TabActiveBackground.B, 0.88f));
        GpuDraw.DrawRoundedRect(gpu, infoPill, 8f, theme.Border);
        GpuDraw.DrawText(gpu, cache, $"{_nodes.Count} notes · {_edges.Count} links",
            new GpuRect(infoPill.X + 12f, infoPill.Y + 6f, infoPill.Width - 20f, 16f),
            theme.TextSecondary, 11.5f);

        // Top-right Center Gravity slider (Constellation only)
        if (style == "Constellation")
        {
            float cardW = 210f;
            var card = new GpuRect(rect.X + rect.Width - cardW - 16f, rect.Y + 14f, cardW, 52f);
            GpuDraw.FillRoundedRect(gpu, card, 8f, new GpuColor(theme.TabActiveBackground.R, theme.TabActiveBackground.G, theme.TabActiveBackground.B, 0.9f));
            GpuDraw.DrawRoundedRect(gpu, card, 8f, theme.Border);

            GpuDraw.DrawText(gpu, cache, "Center Gravity", new GpuRect(card.X + 12f, card.Y + 8f, 110f, 16f), theme.TextPrimary, 11.5f, bold: true);
            GpuDraw.DrawText(gpu, cache, $"{_centerGravity:0.000}", new GpuRect(card.X + cardW - 56f, card.Y + 8f, 46f, 16f), theme.TextSecondary, 11.5f);

            var track = new GpuRect(card.X + 12f, card.Y + 34f, cardW - 24f, 4f);
            _gravitySliderTrack = new GpuRect(track.X - 6f, track.Y - 10f, track.Width + 12f, 24f);
            GpuDraw.FillRoundedRect(gpu, track, 2f, theme.Border);

            const float minG = -1f, maxG = 1f;
            float zeroX = track.X + track.Width * ((0f - minG) / (maxG - minG));
            GpuDraw.DrawLine(gpu, zeroX, track.Y - 3f, zeroX, track.Y + 7f, theme.TextMuted, 1f);

            float t = Math.Clamp((_centerGravity - minG) / (maxG - minG), 0f, 1f);
            var fillW = track.Width * t;
            if (fillW > 0.5f)
                GpuDraw.FillRoundedRect(gpu, new GpuRect(track.X, track.Y, fillW, track.Height), 2f, theme.GetAccentColor());

            float thumbX = track.X + fillW;
            GpuDraw.FillCircle(gpu, thumbX, track.Y + 2f, 6f, theme.GetAccentColor());
            GpuDraw.DrawCircle(gpu, thumbX, track.Y + 2f, 6f, GpuColor.FromHex(0xFFFFFF, 0.85f), 1.2f);
        }
        else
        {
            _gravitySliderTrack = default;
        }

        // Bottom-center quick style switcher + Fit button
        float hudW = 326f;
        var hud = new GpuRect(rect.X + (rect.Width - hudW) * 0.5f, rect.Y + rect.Height - 48f, hudW, 34f);
        GpuDraw.FillRoundedRect(gpu, hud, 10f, new GpuColor(theme.TabActiveBackground.R, theme.TabActiveBackground.G, theme.TabActiveBackground.B, 0.9f));
        GpuDraw.DrawRoundedRect(gpu, hud, 10f, theme.Border);

        var items = new (string Id, string Label, float W)[]
        {
            ("Topographical", "Topo", 62f),
            ("Constellation", "Constellation", 96f),
            ("Tree", "Tree", 58f)
        };

        float bx = hud.X + 6f;
        foreach (var (id, label, w) in items)
        {
            var pill = new GpuRect(bx, hud.Y + 4f, w, 26f);
            bool active = style == id;
            var pillHt = Program.Motion.Damp($"graph.hud.{id}", pill.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
            GpuDraw.FillInteractiveSurface(gpu, pill, 7f, theme, active, pillHt);
            GpuDraw.DrawText(gpu, cache, label, new GpuRect(pill.X + 8f, pill.Y + 5f, w - 12f, 16f),
                active ? theme.TextPrimary : theme.TextSecondary, 11.5f, bold: active);
            var captured = id;
            _hudTargets.Add((pill, () => vm.Preferences.GraphViewStyle = captured));
            bx += w + 4f;
        }

        // Divider + Fit button
        GpuDraw.DrawLine(gpu, bx + 2f, hud.Y + 7f, bx + 2f, hud.Y + 27f, theme.Border, 1f);
        var fitBtn = new GpuRect(bx + 8f, hud.Y + 4f, 62f, 26f);
        var fitHt = Program.Motion.Damp("graph.hud.fit", fitBtn.Contains(_hoverX, _hoverY) ? 1f : 0f, 14f);
        GpuDraw.FillInteractiveSurface(gpu, fitBtn, 7f, theme, false, fitHt);
        GpuDraw.DrawText(gpu, cache, "Fit", new GpuRect(fitBtn.X + 22f, fitBtn.Y + 5f, 32f, 16f), theme.TextPrimary, 11.5f);
        _hudTargets.Add((fitBtn, FitCamera));
    }

    private void FitCamera()
    {
        if (_nodes.Count == 0 || _lastRect.Width <= 0 || _lastRect.Height <= 0)
        {
            _camX = 0f;
            _camY = 0f;
            _zoom = 1f;
            return;
        }

        float minX = float.MaxValue, maxX = float.MinValue;
        float minY = float.MaxValue, maxY = float.MinValue;
        foreach (var n in _nodes)
        {
            if (n.X < minX) minX = n.X;
            if (n.X > maxX) maxX = n.X;
            if (n.Y < minY) minY = n.Y;
            if (n.Y > maxY) maxY = n.Y;
        }

        _camX = (minX + maxX) * 0.5f;
        _camY = (minY + maxY) * 0.5f;
        float spanX = MathF.Max(160f, maxX - minX + 120f);
        float spanY = MathF.Max(160f, maxY - minY + 120f);
        float zx = (_lastRect.Width * 0.85f) / spanX;
        float zy = (_lastRect.Height * 0.82f) / spanY;
        _zoom = Math.Clamp(MathF.Min(zx, zy), 0.05f, 1.5f);
    }

    private int HitTestNode(float x, float y)
    {
        var cx = _lastRect.X + _lastRect.Width * 0.5f;
        var cy = _lastRect.Y + _lastRect.Height * 0.5f;
        for (int i = _nodes.Count - 1; i >= 0; i--)
        {
            var (sx, sy) = WorldToScreen(_nodes[i].X + _nodes[i].FloatX, _nodes[i].Y + _nodes[i].FloatY, cx, cy);
            float hitR = MathF.Max(12f, _nodes[i].Radius * _zoom + 4f);
            float dx = x - sx;
            float dy = y - sy;
            if (dx * dx + dy * dy <= hitR * hitR)
                return i;
        }
        return -1;
    }

    private void UpdateGravityFromPointer(float x)
    {
        if (_prefs is null || _gravitySliderTrack.Width <= 12f) return;
        float trackX = _gravitySliderTrack.X + 6f;
        float trackW = _gravitySliderTrack.Width - 12f;
        float t = Math.Clamp((x - trackX) / trackW, 0f, 1f);
        float val = MathF.Round(-1f + t * 2f, 3);
        _prefs.GraphCenterGravity = val;
        _centerGravity = val;
        _alpha = MathF.Max(_alpha, 0.55f);
    }

    public bool OnPointerDown(float x, float y)
    {
        if (!_lastRect.Contains(x, y)) return false;

        if (_gravitySliderTrack.Width > 0 && _gravitySliderTrack.Contains(x, y))
        {
            _isDraggingSlider = true;
            UpdateGravityFromPointer(x);
            return true;
        }

        foreach (var (rect, action) in _hudTargets)
        {
            if (rect.Contains(x, y))
            {
                action();
                return true;
            }
        }

        _downX = x;
        _downY = y;
        _lastPointerX = x;
        _lastPointerY = y;
        _pointerMoved = false;

        int hit = HitTestNode(x, y);
        if (hit >= 0)
        {
            _draggedIndex = hit;
            _hoveredIndex = hit;
            return true;
        }

        _isPanning = true;
        return true;
    }

    private float _hoverX = -1f;
    private float _hoverY = -1f;
    private int _lastHudHoverIdx = -1;

    public bool OnPointerMove(float x, float y)
    {
        _hoverX = x;
        _hoverY = y;
        if (_isDraggingSlider)
        {
            UpdateGravityFromPointer(x);
            return true;
        }

        if (!_lastRect.Contains(x, y) && _draggedIndex < 0 && !_isPanning)
        {
            bool cleared = _hoveredIndex >= 0 || _lastHudHoverIdx >= 0;
            _hoveredIndex = -1;
            _lastHudHoverIdx = -1;
            return cleared;
        }

        float dx = x - _lastPointerX;
        float dy = y - _lastPointerY;
        _lastPointerX = x;
        _lastPointerY = y;

        if (MathF.Abs(x - _downX) > 4f || MathF.Abs(y - _downY) > 4f)
            _pointerMoved = true;

        if (_draggedIndex >= 0 && _draggedIndex < _nodes.Count)
        {
            var cx = _lastRect.X + _lastRect.Width * 0.5f;
            var cy = _lastRect.Y + _lastRect.Height * 0.5f;
            var (wx, wy) = ScreenToWorld(x, y, cx, cy);
            var n = _nodes[_draggedIndex];
            n.Vx = (wx - n.X) * 0.45f;
            n.Vy = (wy - n.Y) * 0.45f;
            n.X = wx;
            n.Y = wy;
            return true;
        }

        if (_isPanning)
        {
            _camX -= dx / _zoom;
            _camY -= dy / _zoom;
            return true;
        }

        int hudIdx = -1;
        for (int i = _hudTargets.Count - 1; i >= 0; i--)
        {
            if (_hudTargets[i].Rect.Contains(x, y))
            {
                hudIdx = i;
                break;
            }
        }
        bool hudChanged = hudIdx != _lastHudHoverIdx;
        _lastHudHoverIdx = hudIdx;

        int prevHover = _hoveredIndex;
        _hoveredIndex = hudIdx >= 0 ? -1 : HitTestNode(x, y);
        return _hoveredIndex != prevHover || hudChanged;
    }

    public bool OnPointerUp(Action<string> openDocument)
    {
        bool handled = _draggedIndex >= 0 || _isPanning || _isDraggingSlider;
        if (_draggedIndex >= 0 && !_pointerMoved && _draggedIndex < _nodes.Count)
        {
            var path = _nodes[_draggedIndex].Doc.Path;
            openDocument(path);
        }
        _draggedIndex = -1;
        _isPanning = false;
        _isDraggingSlider = false;
        return handled;
    }

    public bool OnWheel(int delta, float screenX = float.NaN, float screenY = float.NaN)
    {
        var cx = _lastRect.X + _lastRect.Width * 0.5f;
        var cy = _lastRect.Y + _lastRect.Height * 0.5f;
        var anchorX = float.IsFinite(screenX) ? screenX : cx;
        var anchorY = float.IsFinite(screenY) ? screenY : cy;
        var world = ScreenToWorld(anchorX, anchorY, cx, cy);
        float factor = delta > 0 ? 1.12f : 0.89f;
        _zoom = Math.Clamp(_zoom * factor, 0.05f, 3.0f);
        _camX = world.Wx - (anchorX - cx) / _zoom;
        _camY = world.Wy - (anchorY - cy) / _zoom;
        return true;
    }
}
