using System.Runtime.CompilerServices;
using System.Text;

namespace Templnote.Harness.Providers;

internal static class SseStreamHelper
{
    public static async IAsyncEnumerable<string> ReadDataLinesAsync(
        HttpResponseMessage response,
        [EnumeratorCancellation] CancellationToken ct = default)
    {
        await using var stream = await response.Content.ReadAsStreamAsync(ct);
        using var reader = new StreamReader(stream, Encoding.UTF8);
        while (!ct.IsCancellationRequested)
        {
            var line = await reader.ReadLineAsync(ct);
            if (line is null) yield break;
            if (!line.StartsWith("data:", StringComparison.Ordinal)) continue;
            var data = line["data:".Length..].Trim();
            if (!string.IsNullOrEmpty(data))
                yield return data;
        }
    }
}
