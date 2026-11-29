using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Result<T>
{
    private readonly T _value;
    public bool Ok { get; }
    public string Error { get; }

    public T Value => _value;

    public Result(T value) { _value = value; Ok = true; Error = string.Empty; }
    public Result(string error) { _value = default!; Ok = false; Error = error; }

    public static Result<T> Success(T value) => new(value);
    public static Result<T> Failure(string error) => new(error);

    public static implicit operator Result<T>(T value) => new(value);
}

