using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Document
{
    private readonly List<Block> _blocks = new();
    private readonly Dictionary<string, int> _idIndex = new(StringComparer.Ordinal);
    private bool _fullWidth;
    private bool _hasFullWidth;

    public IReadOnlyList<Block> Blocks => _blocks;
    public List<Block> Snapshot() => _blocks.Select(b => b.Clone()).ToList();
    public int Count => _blocks.Count;

    public void Restore(List<Block> blocks)
    {
        _blocks.Clear();
        foreach (var block in blocks) _blocks.Add(block.Clone());
        RebuildIdIndex();
    }

    private void RebuildIdIndex()
    {
        _idIndex.Clear();
        for (var i = 0; i < _blocks.Count; ++i) _idIndex[_blocks[i].Id] = i;
    }

    public Block? BlockAt(int index) => index >= 0 && index < _blocks.Count ? _blocks[index] : null;
    public Block? FindBlock(string id) => _idIndex.TryGetValue(id, out var row) ? _blocks[row] : null;
    public int IndexOf(string id) => _idIndex.TryGetValue(id, out var row) ? row : -1;

    public bool InsertBlock(int index, Block block)
    {
        if (index < 0 || index > _blocks.Count) return false;
        if (string.IsNullOrEmpty(block.Id) || _idIndex.ContainsKey(block.Id)) return false;
        _blocks.Insert(index, block.Clone());
        for (var i = index; i < _blocks.Count; ++i) _idIndex[_blocks[i].Id] = i;
        return true;
    }

    public bool AppendBlock(Block block) => InsertBlock(_blocks.Count, block);

    public bool RemoveBlock(string id)
    {
        if (!_idIndex.TryGetValue(id, out var row)) return false;
        _idIndex.Remove(id);
        _blocks.RemoveAt(row);
        for (var i = row; i < _blocks.Count; ++i) _idIndex[_blocks[i].Id] = i;
        return true;
    }

    public bool UpdateBlockText(string id, string text)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        block.Text = text;
        return true;
    }

    public bool UpdateBlockType(string id, BlockType type, int headingLevel = 0)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        if (type == BlockType.Heading)
        {
            var level = headingLevel == 0 ? 1 : headingLevel;
            if (level < 1 || level > 6) return false;
            block.Type = type;
            block.HeadingLevel = level;
        }
        else
        {
            block.Type = type;
            block.HeadingLevel = 0;
        }
        if (type == BlockType.Table)
        {
            if (!block.Metadata.ContainsKey("table"))
                block.Metadata["table"] = Block.MetadataFor(BlockType.Table)["table"];
        }
        else if (type == BlockType.Columns)
        {
            if (!block.Metadata.ContainsKey("columns")) block.Metadata["columns"] = 2;
        }
        else if (type == BlockType.Toggle)
        {
            if (!block.Metadata.ContainsKey("collapsed")) block.Metadata["collapsed"] = false;
        }
        return true;
    }

    public bool UpdateBlockAlignment(string id, string align)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        if (align is "center" or "right") block.Metadata["align"] = align;
        else block.Metadata.Remove("align");
        return true;
    }

    public bool UpdateBlockChecked(string id, bool @checked)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        if (@checked) block.Metadata["checked"] = true;
        else block.Metadata.Remove("checked");
        return true;
    }

    public bool UpdateBlockCalloutType(string id, string calloutType)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        if (!string.IsNullOrEmpty(calloutType) && calloutType != "note")
            block.Metadata["calloutType"] = calloutType;
        else
            block.Metadata.Remove("calloutType");
        return true;
    }

    public bool UpdateBlockCodeLanguage(string id, string language)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        var value = language.Trim();
        if (value.Length == 0) block.Metadata.Remove("codeLanguage");
        else block.Metadata["codeLanguage"] = value;
        return true;
    }

    public bool UpdateBlockImageSource(string id, string source)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        var value = source.Trim();
        if (value.Length == 0) block.Metadata.Remove("imageSource");
        else block.Metadata["imageSource"] = value;
        return true;
    }

    public bool UpdateBlockImageWidthRatio(string id, double ratio)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        block.Metadata["imageWidthRatio"] = Math.Clamp(ratio, 0.2, 1.0);
        return true;
    }

    public bool UpdateBlockMetadata(string id, Dictionary<string, object?> metadata)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        // Null values remove keys; other values merge into existing metadata.
        foreach (var pair in metadata)
        {
            if (pair.Value is null) block.Metadata.Remove(pair.Key);
            else block.Metadata[pair.Key] = pair.Value;
        }
        return true;
    }

    public bool UpdateBlockParent(string id, string parentId)
    {
        var block = FindBlock(id);
        if (block is null) return false;
        block.ParentId = parentId ?? string.Empty;
        block.Metadata.Remove("parentId");
        return true;
    }

    public Document Clone()
    {
        var copy = new Document();
        for (var i = 0; i < _blocks.Count; ++i)
        {
            var cloned = _blocks[i].Clone();
            copy._blocks.Add(cloned);
            copy._idIndex[cloned.Id] = i;
        }
        copy._fullWidth = _fullWidth;
        copy._hasFullWidth = _hasFullWidth;
        return copy;
    }

    public bool SetBlock(int index, Block block)
    {
        if (index < 0 || index >= _blocks.Count) return false;
        if (string.IsNullOrEmpty(block.Id)) return false;
        if (_idIndex.TryGetValue(block.Id, out var existingIndex) && existingIndex != index) return false;
        var previousId = _blocks[index].Id;
        if (!string.Equals(previousId, block.Id, StringComparison.Ordinal)) _idIndex.Remove(previousId);
        _blocks[index] = block.Clone();
        _idIndex[block.Id] = index;
        return true;
    }

    public bool MoveBlock(string id, int destination)
    {
        var source = IndexOf(id);
        if (source < 0 || destination < 0 || destination >= _blocks.Count) return false;
        if (source == destination) return true;
        var block = _blocks[source];
        _blocks.RemoveAt(source);
        _blocks.Insert(destination, block);
        var lo = Math.Min(source, destination);
        var hi = Math.Max(source, destination);
        for (var i = lo; i <= hi && i < _blocks.Count; ++i) _idIndex[_blocks[i].Id] = i;
        return true;
    }

    public string SplitBlock(string id, int position)
    {
        var row = IndexOf(id);
        if (row < 0) return string.Empty;
        var block = _blocks[row];
        if (position < 0 || position > block.Text.Length) return string.Empty;

        var tail = block.Text[position..];
        block.Text = block.Text[..position];
        var type = BlockTypes.InheritsOnSplit(block.Type) ? block.Type : BlockType.Paragraph;
        var created = Block.Create(type, tail);
        created.ParentId = block.ParentId;
        if (!InsertBlock(row + 1, created)) return string.Empty;
        return created.Id;
    }

    public bool MergeWithPrevious(string id)
    {
        var row = IndexOf(id);
        if (row <= 0) return false;
        var current = _blocks[row];
        var previous = _blocks[row - 1];
        if (previous.Type is BlockType.Column or BlockType.Columns) return false;
        if (!string.Equals(previous.ParentId, current.ParentId, StringComparison.Ordinal)) return false;
        previous.Text += current.Text;
        return RemoveBlock(id);
    }

    public JsonObject ToJson()
    {
        var blocks = new JsonArray();
        foreach (var block in _blocks) blocks.Add(block.ToJson());
        var obj = new JsonObject
        {
            ["format"] = "templnote",
            ["version"] = 1,
            ["blocks"] = blocks
        };
        if (_hasFullWidth) obj["fullWidth"] = _fullWidth;
        return obj;
    }

    public bool FromJson(JsonObject? json, out string error)
    {
        error = string.Empty;
        if (json is null)
        {
            error = "Document is missing its block list.";
            return false;
        }

        var format = Json.Str(Json.Get(json, "format"));
        if (format.Length > 0 && format != "templnote")
        {
            error = "Not a Templnote document.";
            return false;
        }
        var version = Json.Int(Json.Get(json, "version"), 1);
        if (version < 1)
        {
            error = "Document has an invalid format version.";
            return false;
        }
        if (version > 1)
        {
            error = "Document was created by a newer version of Templnote.";
            return false;
        }
        if (Json.Get(json, "blocks") is not JsonArray incoming)
        {
            error = "Document is missing its block list.";
            return false;
        }

        var parsed = new List<Block>();
        var ids = new HashSet<string>(StringComparer.Ordinal);
        foreach (var value in incoming)
        {
            if (value is not JsonObject blockJson)
            {
                error = "Document contains an invalid block.";
                return false;
            }
            var block = Block.FromJson(blockJson);
            if (block is null)
            {
                error = "Document contains a block without an id.";
                return false;
            }
            if (!ids.Add(block.Id))
            {
                error = "Document contains duplicate block ids.";
                return false;
            }
            parsed.Add(block);
        }

        var hasFull = false;
        var full = false;
        if (json.ContainsKey("fullWidth"))
        {
            full = Json.Bool(json["fullWidth"], false);
            hasFull = true;
        }

        // Atomic assignment only after all validation passes.
        _blocks.Clear();
        foreach (var block in parsed) _blocks.Add(block);
        RebuildIdIndex();
        _fullWidth = full;
        _hasFullWidth = hasFull;
        return true;
    }

    public bool IsFullWidth => _fullWidth;
    public bool HasFullWidthSet => _hasFullWidth;

    public void SetFullWidth(bool value)
    {
        _fullWidth = value;
        _hasFullWidth = true;
    }

    public void ClearFullWidthSet()
    {
        _hasFullWidth = false;
        _fullWidth = false;
    }
}
