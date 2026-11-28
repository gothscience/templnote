using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Result<T>
{
    private readonly T _value;
    public bool Ok { get; }
    public string Error { get; }

    public T Value => _value;
    public T ValueOr(T fallback) => Ok ? _value : fallback;

    public Result(T value) { _value = value; Ok = true; Error = string.Empty; }
    public Result(string error) { _value = default!; Ok = false; Error = error; }

    public static Result<T> Success(T value) => new(value);
    public static Result<T> Failure(string error) => new(error);

    public static implicit operator Result<T>(T value) => new(value);
}

public sealed class VoidResult
{
    public bool Ok { get; }
    public string Error { get; }
    public VoidResult() { Ok = true; Error = string.Empty; }
    public VoidResult(string error) { Ok = false; Error = error; }
}

