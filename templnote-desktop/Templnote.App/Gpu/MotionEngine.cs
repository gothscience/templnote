using System.Diagnostics;
using Templnote.Core;

namespace Templnote.App.Gpu;

public enum Easing
{
    Linear,
    CubicOut,
    CubicInOut,
    QuintOut
}

/// <summary>
/// Centralized, demand-driven animation engine for GPU-rendered UI.
/// Supports time-based tweens, exponential damping, and damped springs.
/// Respects <see cref="Preferences.ReduceMotion"/> as a single global kill-switch.
/// </summary>
public sealed class MotionEngine
{
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private long _lastTicks;

    private readonly Dictionary<string, TweenState> _tweens = new(StringComparer.Ordinal);
    private readonly Dictionary<string, float> _damped = new(StringComparer.Ordinal);
    private readonly Dictionary<string, SpringState> _springs = new(StringComparer.Ordinal);
    private readonly Dictionary<string, ColorTweenState> _colors = new(StringComparer.Ordinal);
    private readonly Dictionary<string, ScrollState> _scrolls = new(StringComparer.Ordinal);
    private const int MaxChannelCount = 4096;

    private void TrimChannels()
    {
        static void Trim<TKey, TValue>(Dictionary<TKey, TValue> values, int max) where TKey : notnull
        {
            if (values.Count <= max) return;
            foreach (var key in values.Keys.Take(values.Count - max).ToArray())
                values.Remove(key);
        }
        Trim(_tweens, MaxChannelCount);
        Trim(_damped, MaxChannelCount);
        Trim(_springs, MaxChannelCount);
        Trim(_colors, MaxChannelCount);
        Trim(_scrolls, MaxChannelCount);
    }

    public float DeltaTime { get; private set; }
    public bool HasActiveAnimations { get; private set; }

    public static bool IsReducedMotion => Preferences.Instance.ReduceMotion;

    private struct TweenState
    {
        public float Start;
        public float Target;
        public float Elapsed;
        public float Duration;
        public Easing Easing;
    }

    private struct SpringState
    {
        public float Value;
        public float Velocity;
    }

    private struct ScrollState
    {
        public float Position;
        public float Velocity;
    }

    private struct ColorTweenState
    {
        public GpuColor Start;
        public GpuColor Current;
        public GpuColor Target;
        public float Elapsed;
        public float Duration;
        public Easing Easing;
    }

    /// <summary>
    /// Advances the frame clock and resets per-frame active tracking.
    /// Call once at the start of each render pass.
    /// </summary>
    public void BeginFrame()
    {
        var now = _clock.ElapsedTicks;
        if (_lastTicks == 0)
        {
            _lastTicks = now;
            DeltaTime = 1f / 60f;
        }
        else
        {
            var dt = (float)(now - _lastTicks) / Stopwatch.Frequency;
            _lastTicks = now;
            DeltaTime = Math.Clamp(dt, 0.0001f, 0.05f);
        }

        HasActiveAnimations = false;
    }

    /// <summary>
    /// Time-based eased transition toward <paramref name="target"/>.
    /// </summary>
    public float Tween(string key, float target, float durationSec = 0.22f, Easing easing = Easing.CubicOut)
    {
        if (_tweens.Count > MaxChannelCount) TrimChannels();
        if (IsReducedMotion || durationSec <= 0f)
        {
            _tweens[key] = new TweenState { Start = target, Target = target, Elapsed = 1f, Duration = 1f, Easing = easing };
            return target;
        }

        if (!_tweens.TryGetValue(key, out var state))
        {
            _tweens[key] = new TweenState { Start = target, Target = target, Elapsed = durationSec, Duration = durationSec, Easing = easing };
            return target;
        }

        var current = EvaluateTween(state);
        if (MathF.Abs(state.Target - target) > 0.0001f)
        {
            state.Start = current;
            state.Target = target;
            state.Elapsed = 0f;
            state.Duration = durationSec;
            state.Easing = easing;
        }

        if (state.Elapsed < state.Duration)
        {
            state.Elapsed = MathF.Min(state.Duration, state.Elapsed + DeltaTime);
            if (state.Elapsed < state.Duration)
                HasActiveAnimations = true;
        }

        _tweens[key] = state;
        return EvaluateTween(state);
    }

    /// <summary>
    /// Framerate-independent exponential smoothing toward <paramref name="target"/>.
    /// Ideal for caret glide and hover highlights.
    /// </summary>
    public float Damp(string key, float target, float speed = 18f)
    {
        if (_damped.Count > MaxChannelCount) TrimChannels();
        if (IsReducedMotion)
        {
            _damped[key] = target;
            return target;
        }

        if (!_damped.TryGetValue(key, out var current))
        {
            _damped[key] = target;
            return target;
        }

        if (MathF.Abs(target - current) <= 0.05f)
        {
            _damped[key] = target;
            return target;
        }

        var factor = 1f - MathF.Exp(-speed * DeltaTime);
        current += (target - current) * factor;
        _damped[key] = current;
        HasActiveAnimations = true;
        return current;
    }

    /// <summary>
    /// Damped harmonic oscillator toward <paramref name="target"/>.
    /// Ideal for interruptible, tactile motion (scroll momentum, drag-and-drop, scale).
    /// </summary>
    public float Spring(string key, float target, float stiffness = 260f, float damping = 24f)
    {
        if (_springs.Count > MaxChannelCount) TrimChannels();
        if (IsReducedMotion)
        {
            _springs[key] = new SpringState { Value = target, Velocity = 0f };
            return target;
        }

        if (!_springs.TryGetValue(key, out var state))
        {
            _springs[key] = new SpringState { Value = target, Velocity = 0f };
            return target;
        }

        var displacement = target - state.Value;
        if (MathF.Abs(displacement) <= 0.05f && MathF.Abs(state.Velocity) <= 0.5f)
        {
            state.Value = target;
            state.Velocity = 0f;
            _springs[key] = state;
            return target;
        }

        var accel = stiffness * displacement - damping * state.Velocity;
        state.Velocity += accel * DeltaTime;
        state.Value += state.Velocity * DeltaTime;
        _springs[key] = state;
        HasActiveAnimations = true;
        return state.Value;
    }

    /// <summary>
    /// Time-based RGBA color transition toward <paramref name="target"/>.
    /// </summary>
    public GpuColor TweenColor(string key, GpuColor target, float durationSec = 0.30f, Easing easing = Easing.CubicOut)
    {
        if (_colors.Count > MaxChannelCount) TrimChannels();
        if (IsReducedMotion || durationSec <= 0f)
        {
            _colors[key] = new ColorTweenState { Start = target, Current = target, Target = target, Elapsed = 1f, Duration = 1f, Easing = easing };
            return target;
        }

        if (!_colors.TryGetValue(key, out var state))
        {
            _colors[key] = new ColorTweenState { Start = target, Current = target, Target = target, Elapsed = durationSec, Duration = durationSec, Easing = easing };
            return target;
        }

        if (!ColorsClose(state.Target, target))
        {
            state.Start = state.Current;
            state.Target = target;
            state.Elapsed = 0f;
            state.Duration = durationSec;
            state.Easing = easing;
        }

        if (state.Elapsed < state.Duration)
        {
            state.Elapsed = MathF.Min(state.Duration, state.Elapsed + DeltaTime);
            var t = Ease(state.Elapsed / state.Duration, state.Easing);
            state.Current = LerpColor(state.Start, state.Target, t);
            if (state.Elapsed < state.Duration)
                HasActiveAnimations = true;
        }
        else
        {
            state.Current = state.Target;
        }

        _colors[key] = state;
        return state.Current;
    }

    /// <summary>
    /// Adds a velocity impulse to an inertial scroll channel.
    /// </summary>
    public void AddScrollImpulse(string key, float delta, float min = 0f, float max = float.MaxValue)
    {
        if (_scrolls.Count > MaxChannelCount) TrimChannels();
        _scrolls.TryGetValue(key, out var state);
        if (IsReducedMotion)
        {
            state.Position = Math.Clamp(state.Position + delta, min, Math.Max(min, max));
            state.Velocity = 0f;
        }
        else
        {
            max = MathF.Max(min, max);
            bool overscrolling = (state.Position < min && delta < 0f) || (state.Position > max && delta > 0f);
            float scale = overscrolling ? 3.2f : 9.5f;
            state.Velocity += delta * scale;
        }
        _scrolls[key] = state;
    }

    /// <summary>
    /// Sets an inertial scroll channel position directly and clears velocity.
    /// </summary>
    public void SetScroll(string key, float position)
    {
        if (_scrolls.Count > MaxChannelCount) TrimChannels();
        _scrolls[key] = new ScrollState { Position = position, Velocity = 0f };
    }

    /// <summary>
    /// Steps an inertial scroll channel with exponential friction and subtle rubber-band overscroll bounce.
    /// </summary>
    public float Scroll(string key, float min, float max)
    {
        max = MathF.Max(min, max);
        if (!_scrolls.TryGetValue(key, out var state))
        {
            state = new ScrollState { Position = Math.Clamp(0f, min, max), Velocity = 0f };
            _scrolls[key] = state;
            return state.Position;
        }

        if (IsReducedMotion)
        {
            state.Position = Math.Clamp(state.Position, min, max);
            state.Velocity = 0f;
            _scrolls[key] = state;
            return state.Position;
        }

        var dt = DeltaTime;
        state.Position += state.Velocity * dt;
        const float maxOverscroll = 56f;
        if (state.Position < min - maxOverscroll)
        {
            state.Position = min - maxOverscroll;
            if (state.Velocity < 0f) state.Velocity = 0f;
        }
        else if (state.Position > max + maxOverscroll)
        {
            state.Position = max + maxOverscroll;
            if (state.Velocity > 0f) state.Velocity = 0f;
        }

        // Exponential friction decay
        state.Velocity *= MathF.Exp(-8.5f * dt);

        // Subtle rubber-band spring at edges
        if (state.Position < min)
        {
            var overscroll = min - state.Position;
            state.Velocity += (overscroll * 180f - state.Velocity * 16f) * dt;
            if (overscroll < 0.25f && MathF.Abs(state.Velocity) < 1f)
            {
                state.Position = min;
                state.Velocity = 0f;
            }
        }
        else if (state.Position > max)
        {
            var overscroll = max - state.Position;
            state.Velocity += (overscroll * 180f - state.Velocity * 16f) * dt;
            if (MathF.Abs(overscroll) < 0.25f && MathF.Abs(state.Velocity) < 1f)
            {
                state.Position = max;
                state.Velocity = 0f;
            }
        }

        if (MathF.Abs(state.Velocity) > 0.5f || state.Position < min || state.Position > max)
            HasActiveAnimations = true;
        else
            state.Velocity = 0f;

        _scrolls[key] = state;
        return state.Position;
    }

    /// <summary>
    /// Marks the current frame as needing another vsync tick (e.g. for continuous caret pulse).
    /// </summary>
    public void RequestFrame()
    {
        if (!IsReducedMotion)
            HasActiveAnimations = true;
    }

    /// <summary>
    /// Immediately snaps all tracked states for <paramref name="key"/> to <paramref name="value"/>.
    /// </summary>
    public void Snap(string key, float value)
    {
        _tweens[key] = new TweenState { Start = value, Target = value, Elapsed = 1f, Duration = 1f };
        _damped[key] = value;
        _springs[key] = new SpringState { Value = value, Velocity = 0f };
        if (_scrolls.ContainsKey(key)) _scrolls[key] = new ScrollState { Position = value, Velocity = 0f };
        if (_colors.TryGetValue(key, out var color))
        {
            color.Start = color.Current = color.Target;
            color.Elapsed = color.Duration;
            _colors[key] = color;
        }
    }

    private static float EvaluateTween(in TweenState state)
    {
        if (state.Duration <= 0f || state.Elapsed >= state.Duration)
            return state.Target;
        var t = Ease(state.Elapsed / state.Duration, state.Easing);
        return state.Start + (state.Target - state.Start) * t;
    }

    private static float Ease(float t, Easing easing)
    {
        t = Math.Clamp(t, 0f, 1f);
        return easing switch
        {
            Easing.Linear => t,
            Easing.CubicOut => 1f - MathF.Pow(1f - t, 3f),
            Easing.CubicInOut => t < 0.5f ? 4f * t * t * t : 1f - MathF.Pow(-2f * t + 2f, 3f) * 0.5f,
            Easing.QuintOut => 1f - MathF.Pow(1f - t, 5f),
            _ => t
        };
    }

    private static bool ColorsClose(GpuColor a, GpuColor b) => GpuColor.Close(a, b, 0.002f);

    private static GpuColor LerpColor(GpuColor a, GpuColor b, float t) => GpuColor.Lerp(a, b, t);
}
