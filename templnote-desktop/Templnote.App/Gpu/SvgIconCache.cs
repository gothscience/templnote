using System.Globalization;
using System.Numerics;
using System.Text.RegularExpressions;
using Silk.NET.Core.Native;
using Silk.NET.Direct2D;
using Silk.NET.Maths;

namespace Templnote.App.Gpu;

/// <summary>
/// Parses Fluent 16x16 SVG path data from Assets/*.svg into cached
/// ID2D1PathGeometry instances and renders them at any position/size/tint.
/// </summary>
public sealed unsafe partial class SvgIconCache : IDisposable
{
    private readonly GpuDevice _gpu;
    private readonly Dictionary<string, List<nint>> _geometries = new(StringComparer.OrdinalIgnoreCase);

    [GeneratedRegex(@"d=""([^""]+)""")]
    private static partial Regex PathDataRegex();

    [GeneratedRegex(@"[MLHVCSQTAZmlhvcsqtaz]|[-+]?(?:\d*\.\d+|\d+)(?:[eE][-+]?\d+)?")]
    private static partial Regex TokenRegex();

    public SvgIconCache(GpuDevice gpu) => _gpu = gpu;

    public void DrawIcon(string fileName, float x, float y, float size, GpuColor color)
    {
        if (!_geometries.TryGetValue(fileName, out var list))
        {
            list = LoadSvgGeometries(fileName);
            _geometries[fileName] = list;
        }

        if (list.Count == 0) return;

        var scale = size / 16f;
        Matrix3X2<float> prev = default;
        _gpu.Context->GetTransform(&prev);
        var m = Matrix3x2.CreateScale(scale, scale) * Matrix3x2.CreateTranslation(x, y);
        var prevSys = new Matrix3x2(prev.M11, prev.M12, prev.M21, prev.M22, prev.M31, prev.M32);
        var combinedSys = m * prevSys;
        var combined = new Matrix3X2<float>(
            combinedSys.M11, combinedSys.M12,
            combinedSys.M21, combinedSys.M22,
            combinedSys.M31, combinedSys.M32);
        _gpu.Context->SetTransform(&combined);

        var brush = (ID2D1Brush*)_gpu.GetBrush(color.ToD2D());
        foreach (var ptr in list)
            _gpu.Context->FillGeometry((ID2D1Geometry*)ptr, brush, null);

        _gpu.Context->SetTransform(&prev);
    }

    private List<nint> LoadSvgGeometries(string fileName)
    {
        var result = new List<nint>();
        var path = Path.Combine(AppContext.BaseDirectory, "Assets", fileName);
        if (!File.Exists(path)) return result;

        var svg = File.ReadAllText(path);
        foreach (Match match in PathDataRegex().Matches(svg))
        {
            var geom = BuildPathGeometry(match.Groups[1].Value);
            if (geom != 0) result.Add(geom);
        }
        return result;
    }

    private nint BuildPathGeometry(string d)
    {
        ComPtr<ID2D1PathGeometry> geom = default;
        if (_gpu.Factory->CreatePathGeometry(ref geom) < 0) return 0;

        ComPtr<ID2D1GeometrySink> sink = default;
        if (geom.Open(ref sink) < 0) { geom.Dispose(); return 0; }

        var tokens = TokenRegex().Matches(d).Select(m => m.Value).ToList();
        int i = 0;
        char cmd = 'M';
        float cx = 0, cy = 0, sx = 0, sy = 0;
        bool figureOpen = false;

        float NextFloat() => float.Parse(tokens[i++], CultureInfo.InvariantCulture);
        bool HasNum() => i < tokens.Count && !char.IsLetter(tokens[i][0]);

        try
        {
            while (i < tokens.Count)
            {
                if (char.IsLetter(tokens[i][0]))
                    cmd = tokens[i++][0];

                switch (cmd)
                {
                    case 'M':
                    case 'm':
                    {
                        var rel = cmd == 'm';
                        var x = NextFloat() + (rel ? cx : 0);
                        var y = NextFloat() + (rel ? cy : 0);
                        if (figureOpen) sink.EndFigure(FigureEnd.Open);
                        sink.BeginFigure(new Vector2D<float>(x, y), FigureBegin.Filled);
                        figureOpen = true;
                        cx = sx = x;
                        cy = sy = y;
                        cmd = rel ? 'l' : 'L';
                        break;
                    }
                    case 'L':
                    case 'l':
                    {
                        var rel = cmd == 'l';
                        var x = NextFloat() + (rel ? cx : 0);
                        var y = NextFloat() + (rel ? cy : 0);
                        sink.AddLine(new Vector2D<float>(x, y));
                        cx = x; cy = y;
                        break;
                    }
                    case 'H':
                    case 'h':
                    {
                        var rel = cmd == 'h';
                        var x = NextFloat() + (rel ? cx : 0);
                        sink.AddLine(new Vector2D<float>(x, cy));
                        cx = x;
                        break;
                    }
                    case 'V':
                    case 'v':
                    {
                        var rel = cmd == 'v';
                        var y = NextFloat() + (rel ? cy : 0);
                        sink.AddLine(new Vector2D<float>(cx, y));
                        cy = y;
                        break;
                    }
                    case 'C':
                    case 'c':
                    {
                        var rel = cmd == 'c';
                        var x1 = NextFloat() + (rel ? cx : 0);
                        var y1 = NextFloat() + (rel ? cy : 0);
                        var x2 = NextFloat() + (rel ? cx : 0);
                        var y2 = NextFloat() + (rel ? cy : 0);
                        var x = NextFloat() + (rel ? cx : 0);
                        var y = NextFloat() + (rel ? cy : 0);
                        var seg = new BezierSegment(
                            new Vector2D<float>(x1, y1),
                            new Vector2D<float>(x2, y2),
                            new Vector2D<float>(x, y));
                        sink.AddBezier(in seg);
                        cx = x; cy = y;
                        break;
                    }
                    case 'Z':
                    case 'z':
                        if (figureOpen)
                        {
                            sink.EndFigure(FigureEnd.Closed);
                            figureOpen = false;
                        }
                        cx = sx; cy = sy;
                        break;
                    default:
                        if (HasNum()) i++;
                        break;
                }
            }

            if (figureOpen)
                sink.EndFigure(FigureEnd.Open);
            sink.Close();
        }
        catch
        {
            sink.Dispose();
            geom.Dispose();
            return 0;
        }

        sink.Dispose();
        var handle = (nint)geom.Handle;
        return handle;
    }

    public void Dispose()
    {
        foreach (var list in _geometries.Values)
            foreach (var ptr in list)
                DWriteCom.Release(ptr);
        _geometries.Clear();
    }
}
