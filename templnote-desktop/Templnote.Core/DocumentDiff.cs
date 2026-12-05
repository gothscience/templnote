using System.Text.Json.Nodes;
using Templnote.Engine;

namespace Templnote.Core;

public enum DiffKind { Context, Added, Removed, Modified }

/// <summary>One line of a block-level document diff. For Modified, Text is the new
/// content and OldText the previous content.</summary>
public sealed record DiffLine(DiffKind Kind, string Text, string BlockType, string? OldText = null);

/// <summary>
/// Block-level diff between two document snapshots (by block id where possible,
/// falling back to an LCS over block contents). Used by the version-history diff view.
/// </summary>
public static class DocumentDiff
{
    private sealed record Entry(string Id, string Type, string Text);

    public static List<DiffLine> Diff(JsonArray? oldBlocksJson, JsonArray? newBlocksJson)
    {
        var oldList = Parse(oldBlocksJson);
        var newList = Parse(newBlocksJson);

        // Oversized inputs: fall back to id-based comparison only (no O(n·m) LCS table).
        if ((long)oldList.Count * newList.Count > 4_000_000)
            return DiffById(oldList, newList);

        var keysOld = oldList.Select(KeyOf).ToList();
        var keysNew = newList.Select(KeyOf).ToList();
        var lcs = new int[oldList.Count + 1, newList.Count + 1];
        for (var i = oldList.Count - 1; i >= 0; --i)
        {
            for (var j = newList.Count - 1; j >= 0; --j)
            {
                lcs[i, j] = keysOld[i] == keysNew[j]
                    ? lcs[i + 1, j + 1] + 1
                    : Math.Max(lcs[i + 1, j], lcs[i, j + 1]);
            }
        }

        var lines = new List<DiffLine>();
        int x = 0, y = 0;
        while (x < oldList.Count || y < newList.Count)
        {
            if (x < oldList.Count && y < newList.Count && keysOld[x] == keysNew[y])
            {
                if (oldList[x].Text == newList[y].Text)
                    lines.Add(new DiffLine(DiffKind.Context, newList[y].Text, newList[y].Type));
                else
                    lines.Add(new DiffLine(DiffKind.Modified, newList[y].Text, newList[y].Type, oldList[x].Text));
                ++x;
                ++y;
            }
            else if (y < newList.Count && (x >= oldList.Count || lcs[x, y + 1] >= lcs[x + 1, y]))
            {
                lines.Add(new DiffLine(DiffKind.Added, newList[y].Text, newList[y].Type));
                ++y;
            }
            else
            {
                lines.Add(new DiffLine(DiffKind.Removed, oldList[x].Text, oldList[x].Type));
                ++x;
            }
        }
        return lines;
    }

    private static string KeyOf(Entry entry)
        => entry.Id.Length > 0 ? "id:" + entry.Id : entry.Type + "\n" + entry.Text;

    private static List<DiffLine> DiffById(List<Entry> oldList, List<Entry> newList)
    {
        var lines = new List<DiffLine>();
        var oldById = oldList.Where(e => e.Id.Length > 0).GroupBy(e => e.Id).ToDictionary(g => g.Key, g => g.First(), StringComparer.Ordinal);
        var newById = newList.Where(e => e.Id.Length > 0).GroupBy(e => e.Id).ToDictionary(g => g.Key, g => g.First(), StringComparer.Ordinal);
        foreach (var entry in newList)
        {
            if (entry.Id.Length > 0 && oldById.TryGetValue(entry.Id, out var old))
            {
                lines.Add(old.Text == entry.Text
                    ? new DiffLine(DiffKind.Context, entry.Text, entry.Type)
                    : new DiffLine(DiffKind.Modified, entry.Text, entry.Type, old.Text));
            }
            else lines.Add(new DiffLine(DiffKind.Added, entry.Text, entry.Type));
        }
        foreach (var entry in oldList)
        {
            if (entry.Id.Length == 0 || !newById.ContainsKey(entry.Id))
                lines.Add(new DiffLine(DiffKind.Removed, entry.Text, entry.Type));
        }
        return lines;
    }

    private static List<Entry> Parse(JsonArray? blocks)
    {
        var result = new List<Entry>();
        if (blocks is null) return result;
        foreach (var node in blocks)
        {
            if (node is not JsonObject block) continue;
            result.Add(new Entry(
                Json.Str(Json.Get(block, "id")),
                Json.Str(Json.Get(block, "type")),
                Json.Str(Json.Get(block, "text"))));
        }
        return result;
    }
}
