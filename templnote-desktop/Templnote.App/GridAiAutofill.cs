using Templnote.Core;
using Templnote.Engine;

namespace Templnote.App;

/// <summary>
/// Runs direct, non-agentic completion requests to fill empty grid cells.
/// Kept outside the unsafe GPU editor type so async code is valid.
/// </summary>
public static class GridAiAutofill
{
    public static async Task<List<(string Path, string Value)>> GenerateAsync(
        HarnessClient harness,
        GridSchema schema,
        GridPropertyDefinition prop,
        IReadOnlyList<GridRowView> rows)
    {
        var updates = new List<(string Path, string Value)>();
        foreach (var row in rows)
        {
            if (row.Values.TryGetValue(prop.Id, out var existing) && !string.IsNullOrWhiteSpace(existing))
                continue;
            var context = string.Join("\n", row.Values
                .Where(kv => kv.Key != prop.Id)
                .Select(kv => $"{schema.FindProperty(kv.Key)?.Name ?? kv.Key}: {kv.Value}"));
            var prompt = $"""
                You are filling one database property. Return only the value, without explanation or quotes.
                Property: {prop.Name}
                Type: {prop.Type}
                Instruction: {(prop.AiAutofillPrompt == "__grid_ai_column__" ? "Infer a concise, useful value from the row title and other properties." : prop.AiAutofillPrompt)}

                Row title: {row.Title}
                Other properties:
                {context}
                """;
            var output = (await harness.CompleteTextAsync(prompt)).Trim();
            if (output.Length > 0)
            {
                var clean = output.Trim('`', '"', '\'', '\r', '\n', ' ');
                if (prop.Type == GridPropertyType.Number &&
                    !double.TryParse(clean, System.Globalization.NumberStyles.Float,
                        System.Globalization.CultureInfo.InvariantCulture, out _))
                    continue;
                updates.Add((row.DocPath, clean));
            }
        }
        return updates;
    }
}
