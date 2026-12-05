using System.Text.Json;
using System.Text.Json.Nodes;

namespace Templnote.Engine;

public sealed class Document
{
    private readonly List<Block> _blocks = new();
    private readonly Dictionary<string, int> _idIndex = new(StringComparer.Ordinal);
    private bool _fullWidth;
    private bool _hasFullWidth;
    private string? _coverUrl;
    private float _coverOffsetY = 0.5f;
    private string? _pageIcon;
    private string? _fontStyle;
    private bool? _smallText;
    private bool _locked;
    private bool _propertiesExpanded = true;
    private string? _gridId;
    private string? _rowId;
    private readonly Dictionary<string, string> _pageProperties = new(StringComparer.Ordinal);

    public IReadOnlyList<Block> Blocks => _blocks;
    public List<Block> Snapshot() => _blocks.Select(b => b.Clone()).ToList();
    public int Count => _blocks.Count;

    public void Restore(List<Block> blocks)
    {
        _blocks.Clear();
        foreach (var block in blocks) _blocks.Add(block.Clone());
        RebuildIdIndex();
    }

    public void Restore(Document document)
    {
        Restore(document.Snapshot());
        _fullWidth = document._fullWidth;
        _hasFullWidth = document._hasFullWidth;
        _coverUrl = document._coverUrl;
        _coverOffsetY = document._coverOffsetY;
        _pageIcon = document._pageIcon;
        _fontStyle = document._fontStyle;
        _smallText = document._smallText;
        _locked = document._locked;
        _propertiesExpanded = document._propertiesExpanded;
        _gridId = document._gridId;
        _rowId = document._rowId;
        _pageProperties.Clear();
        foreach (var pair in document._pageProperties)
            _pageProperties[pair.Key] = pair.Value;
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
        block.Metadata["imageWidthRatio"] = double.IsFinite(ratio) ? Math.Clamp(ratio, 0.2, 1.0) : 1.0;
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
        parentId ??= string.Empty;
        if (string.Equals(id, parentId, StringComparison.Ordinal)) return false;
        if (parentId.Length > 0)
        {
            if (FindBlock(parentId) is null) return false;
            // Reject cycles: walking up from the proposed parent must not reach
            // this block. SetMetadata used to bypass the guard in MoveBlock.
            var visited = new HashSet<string>(StringComparer.Ordinal) { id };
            var ancestor = parentId;
            while (ancestor.Length > 0)
            {
                if (!visited.Add(ancestor)) return false;
                ancestor = FindBlock(ancestor)?.ParentId ?? string.Empty;
            }
        }
        block.ParentId = parentId;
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
        copy._coverUrl = _coverUrl;
        copy._coverOffsetY = _coverOffsetY;
        copy._pageIcon = _pageIcon;
        copy._fontStyle = _fontStyle;
        copy._smallText = _smallText;
        copy._locked = _locked;
        copy._propertiesExpanded = _propertiesExpanded;
        copy._gridId = _gridId;
        copy._rowId = _rowId;
        foreach (var kv in _pageProperties) copy._pageProperties[kv.Key] = kv.Value;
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

    /// <summary>Moves a UTF-16 index off the middle of a surrogate pair so edits
    /// and splits never create lone surrogates.</summary>
    public static int SnapToCodePointBoundary(string text, int position)
    {
        if (position <= 0 || position >= text.Length) return Math.Clamp(position, 0, text.Length);
        if (char.IsLowSurrogate(text[position]) && char.IsHighSurrogate(text[position - 1]))
            return position - 1;
        return position;
    }

    public string SplitBlock(string id, int position)
    {
        var row = IndexOf(id);
        if (row < 0) return string.Empty;
        var block = _blocks[row];
        position = SnapToCodePointBoundary(block.Text, position);
        if (position < 0 || position > block.Text.Length) return string.Empty;

        var tail = block.Text[position..];
        var spans = block.Spans;
        block.Text = block.Text[..position];
        if (spans.Count > 0)
        {
            block.SetSpans(spans
                .Select(s => s with { End = Math.Min(s.End, position) })
                .Where(s => s.End > s.Start));
        }
        var type = BlockTypes.InheritsOnSplit(block.Type) ? block.Type : BlockType.Paragraph;
        var created = Block.Create(type, tail);
        created.ParentId = block.ParentId;
        if (spans.Count > 0)
        {
            created.SetSpans(spans
                .Where(s => s.End > position)
                .Select(s => s with { Start = Math.Max(s.Start, position) - position, End = s.End - position }));
        }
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
        var previousSpans = previous.Spans;
        var currentSpans = current.Spans;
        var offset = previous.Text.Length;
        previous.Text += current.Text;
        if (previousSpans.Count > 0 || currentSpans.Count > 0)
        {
            previous.SetSpans(previousSpans.Concat(
                currentSpans.Select(s => s with { Start = s.Start + offset, End = s.End + offset })));
        }
        return RemoveBlock(id);
    }

    /// <summary>Ids of the block and all its descendants, in document order.</summary>
    public List<string> CollectSubtreeIds(string rootId)
    {
        var result = new List<string>();
        if (IndexOf(rootId) < 0) return result;
        var ids = new HashSet<string>(StringComparer.Ordinal) { rootId };
        var queue = new Queue<string>();
        queue.Enqueue(rootId);
        while (queue.Count > 0)
        {
            var parent = queue.Dequeue();
            foreach (var candidate in _blocks)
            {
                if (string.Equals(candidate.ParentId, parent, StringComparison.Ordinal) && ids.Add(candidate.Id))
                    queue.Enqueue(candidate.Id);
            }
        }
        foreach (var block in _blocks)
        {
            if (ids.Contains(block.Id)) result.Add(block.Id);
        }
        return result;
    }

    /// <summary>
    /// Deep-clones the subtree rooted at <paramref name="rootId"/> with fresh ids,
    /// remapping parent references inside the clone. The root clone keeps the
    /// original root's parent. Used by Duplicate-block and block paste.
    /// </summary>
    public List<Block> CloneSubtreeWithNewIds(string rootId)
    {
        var result = new List<Block>();
        var subtreeIds = CollectSubtreeIds(rootId);
        if (subtreeIds.Count == 0) return result;
        var idMap = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var id in subtreeIds) idMap[id] = Guid.NewGuid().ToString("D");
        foreach (var id in subtreeIds)
        {
            var source = FindBlock(id)!;
            var copy = source.Clone();
            copy.Id = idMap[id];
            if (copy.ParentId.Length > 0 && idMap.TryGetValue(copy.ParentId, out var newParent))
                copy.ParentId = newParent;
            result.Add(copy);
        }
        return result;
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
        if (!string.IsNullOrWhiteSpace(_coverUrl))
        {
            obj["coverUrl"] = _coverUrl;
            obj["coverOffsetY"] = Math.Clamp(_coverOffsetY, 0f, 1f);
        }
        if (!string.IsNullOrWhiteSpace(_pageIcon)) obj["pageIcon"] = _pageIcon;
        if (!string.IsNullOrWhiteSpace(_fontStyle)) obj["fontStyle"] = _fontStyle;
        if (_smallText.HasValue) obj["smallText"] = _smallText.Value;
        if (_locked) obj["locked"] = true;
        if (!_propertiesExpanded) obj["propertiesExpanded"] = false;
        if (!string.IsNullOrWhiteSpace(_gridId)) obj["gridId"] = _gridId;
        if (!string.IsNullOrWhiteSpace(_rowId)) obj["rowId"] = _rowId;
        if (_pageProperties.Count > 0)
        {
            var props = new JsonObject();
            foreach (var kv in _pageProperties) props[kv.Key] = kv.Value;
            obj["properties"] = props;
        }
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

        if (!ValidateFormatAndVersion(Json.Str(Json.Get(json, "format")), Json.Int(Json.Get(json, "version"), 1), out error))
            return false;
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
        var coverUrl = Json.Str(Json.Get(json, "coverUrl"));
        var coverOffsetY = (float)Json.Double(Json.Get(json, "coverOffsetY"), 0.5);
        var pageIcon = Json.Str(Json.Get(json, "pageIcon"));
        var fontStyle = Json.Str(Json.Get(json, "fontStyle"));
        bool? smallText = json.ContainsKey("smallText") ? Json.Bool(json["smallText"], false) : null;
        var locked = Json.Bool(Json.Get(json, "locked"), false);
        var propsExpanded = Json.Bool(Json.Get(json, "propertiesExpanded"), true);
        var gridId = Json.Str(Json.Get(json, "gridId"));
        if (gridId.Length == 0) gridId = Json.Str(Json.Get(json, "databaseId"));
        var rowId = Json.Str(Json.Get(json, "rowId"));
        var props = new Dictionary<string, string>(StringComparer.Ordinal);
        if (Json.Get(json, "properties") is JsonObject propObj)
        {
            foreach (var kv in propObj)
            {
                if (!string.IsNullOrWhiteSpace(kv.Key) && kv.Value is JsonValue jv && jv.TryGetValue<string>(out var val))
                    props[kv.Key] = val;
            }
        }

        // Atomic assignment only after all validation passes.
        ApplyLoadedState(
            parsed, full, hasFull,
            string.IsNullOrWhiteSpace(coverUrl) ? null : coverUrl,
            Math.Clamp(coverOffsetY, 0f, 1f),
            string.IsNullOrWhiteSpace(pageIcon) ? null : pageIcon,
            string.IsNullOrWhiteSpace(fontStyle) ? null : fontStyle,
            smallText, locked, propsExpanded,
            string.IsNullOrWhiteSpace(gridId) ? null : gridId,
            string.IsNullOrWhiteSpace(rowId) ? null : rowId,
            props);
        return true;
    }

    public bool FromUtf8Json(ReadOnlySpan<byte> utf8Json, out int tnRevision, out ulong tnLamport, out string error)
    {
        tnRevision = 0;
        tnLamport = 0;
        error = string.Empty;

        try
        {
            var reader = new Utf8JsonReader(utf8Json, new JsonReaderOptions
            {
                AllowTrailingCommas = true,
                CommentHandling = JsonCommentHandling.Skip
            });

            if (!reader.Read() || reader.TokenType != JsonTokenType.StartObject)
            {
                error = "Invalid document JSON.";
                return false;
            }

            string format = string.Empty;
            int version = 1;
            bool hasFull = false;
            bool full = false;
            string? coverUrl = null;
            float coverOffsetY = 0.5f;
            string? pageIcon = null;
            string? fontStyle = null;
            bool? smallText = null;
            bool locked = false;
            bool propsExpanded = true;
            string? gridId = null;
            string? rowId = null;
            var props = new Dictionary<string, string>(StringComparer.Ordinal);
            bool hasBlocks = false;
            var parsed = new List<Block>();
            var ids = new HashSet<string>(StringComparer.Ordinal);

            while (reader.Read())
            {
                if (reader.TokenType == JsonTokenType.EndObject) break;
                if (reader.TokenType != JsonTokenType.PropertyName) continue;

                if (reader.ValueTextEquals("format"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.String) format = reader.GetString() ?? string.Empty;
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("version"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.Number && reader.TryGetInt32(out var v)) version = v;
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("fullWidth"u8))
                {
                    reader.Read();
                    if (reader.TokenType is JsonTokenType.True or JsonTokenType.False)
                    {
                        full = reader.GetBoolean();
                        hasFull = true;
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("coverUrl"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.String)
                    {
                        var val = reader.GetString();
                        coverUrl = string.IsNullOrWhiteSpace(val) ? null : val;
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("coverOffsetY"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.Number && reader.TryGetSingle(out var off))
                        coverOffsetY = Math.Clamp(off, 0f, 1f);
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("pageIcon"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.String)
                    {
                        var val = reader.GetString();
                        pageIcon = string.IsNullOrWhiteSpace(val) ? null : val;
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("fontStyle"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.String)
                    {
                        var val = reader.GetString();
                        fontStyle = string.IsNullOrWhiteSpace(val) ? null : val;
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("smallText"u8))
                {
                    reader.Read();
                    if (reader.TokenType is JsonTokenType.True or JsonTokenType.False)
                        smallText = reader.GetBoolean();
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("locked"u8))
                {
                    reader.Read();
                    if (reader.TokenType is JsonTokenType.True or JsonTokenType.False)
                        locked = reader.GetBoolean();
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("propertiesExpanded"u8))
                {
                    reader.Read();
                    if (reader.TokenType is JsonTokenType.True or JsonTokenType.False)
                        propsExpanded = reader.GetBoolean();
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("gridId"u8) || reader.ValueTextEquals("databaseId"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.String)
                    {
                        var val = reader.GetString();
                        gridId = string.IsNullOrWhiteSpace(val) ? null : val;
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("rowId"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.String)
                    {
                        var val = reader.GetString();
                        rowId = string.IsNullOrWhiteSpace(val) ? null : val;
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("properties"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.StartObject)
                    {
                        while (reader.Read() && reader.TokenType != JsonTokenType.EndObject)
                        {
                            if (reader.TokenType != JsonTokenType.PropertyName) continue;
                            var k = reader.GetString() ?? string.Empty;
                            reader.Read();
                            if (reader.TokenType == JsonTokenType.String && !string.IsNullOrWhiteSpace(k))
                                props[k] = reader.GetString() ?? string.Empty;
                            else
                                reader.Skip();
                        }
                    }
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("tnRevision"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.Number && reader.TryGetInt32(out var rev)) tnRevision = rev;
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("tnLamport"u8))
                {
                    reader.Read();
                    if (reader.TokenType == JsonTokenType.Number && reader.TryGetUInt64(out var lamp)) tnLamport = lamp;
                    else reader.Skip();
                }
                else if (reader.ValueTextEquals("blocks"u8))
                {
                    reader.Read();
                    if (reader.TokenType != JsonTokenType.StartArray)
                    {
                        error = "Document is missing its block list.";
                        return false;
                    }
                    hasBlocks = true;
                    while (reader.Read())
                    {
                        if (reader.TokenType == JsonTokenType.EndArray) break;
                        if (reader.TokenType != JsonTokenType.StartObject)
                        {
                            error = "Document contains an invalid block.";
                            return false;
                        }
                        var block = ReadBlock(ref reader);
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
                }
                else
                {
                    reader.Read();
                    reader.Skip();
                }
            }

            if (!ValidateFormatAndVersion(format, version, out error))
                return false;
            if (!hasBlocks)
            {
                error = "Document is missing its block list.";
                return false;
            }

            ApplyLoadedState(
                parsed, full, hasFull, coverUrl, coverOffsetY, pageIcon, fontStyle,
                smallText, locked, propsExpanded, gridId, rowId, props);
            return true;
        }
        catch (JsonException ex)
        {
            error = "Invalid document JSON: " + ex.Message;
            return false;
        }
    }

    private static bool ValidateFormatAndVersion(string format, int version, out string error)
    {
        error = string.Empty;
        if (format.Length > 0 && format != "templnote")
        {
            error = "Not a Templnote document.";
            return false;
        }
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
        return true;
    }

    private void ApplyLoadedState(
        List<Block> parsed,
        bool full,
        bool hasFull,
        string? coverUrl,
        float coverOffsetY,
        string? pageIcon,
        string? fontStyle,
        bool? smallText,
        bool locked,
        bool propsExpanded,
        string? gridId,
        string? rowId,
        Dictionary<string, string> props)
    {
        _blocks.Clear();
        _blocks.AddRange(parsed);
        RebuildIdIndex();
        _fullWidth = full;
        _hasFullWidth = hasFull;
        _coverUrl = coverUrl;
        _coverOffsetY = coverOffsetY;
        _pageIcon = pageIcon;
        _fontStyle = fontStyle;
        _smallText = smallText;
        _locked = locked;
        _propertiesExpanded = propsExpanded;
        _gridId = gridId;
        _rowId = rowId;
        _pageProperties.Clear();
        foreach (var kv in props) _pageProperties[kv.Key] = kv.Value;
    }

    private static Block? ReadBlock(ref Utf8JsonReader reader)
    {
        string id = string.Empty;
        string parentId = string.Empty;
        string typeName = string.Empty;
        string text = string.Empty;
        int headingLevel = 0;
        Dictionary<string, object?>? metadata = null;

        while (reader.Read())
        {
            if (reader.TokenType == JsonTokenType.EndObject) break;
            if (reader.TokenType != JsonTokenType.PropertyName) continue;

            if (reader.ValueTextEquals("id"u8))
            {
                reader.Read();
                if (reader.TokenType == JsonTokenType.String) id = reader.GetString() ?? string.Empty;
                else reader.Skip();
            }
            else if (reader.ValueTextEquals("parentId"u8))
            {
                reader.Read();
                if (reader.TokenType == JsonTokenType.String) parentId = reader.GetString() ?? string.Empty;
                else reader.Skip();
            }
            else if (reader.ValueTextEquals("type"u8))
            {
                reader.Read();
                if (reader.TokenType == JsonTokenType.String) typeName = reader.GetString() ?? string.Empty;
                else reader.Skip();
            }
            else if (reader.ValueTextEquals("text"u8))
            {
                reader.Read();
                if (reader.TokenType == JsonTokenType.String) text = reader.GetString() ?? string.Empty;
                else reader.Skip();
            }
            else if (reader.ValueTextEquals("headingLevel"u8))
            {
                reader.Read();
                if (reader.TokenType == JsonTokenType.Number && reader.TryGetInt32(out var lvl)) headingLevel = lvl;
                else reader.Skip();
            }
            else if (reader.ValueTextEquals("metadata"u8))
            {
                reader.Read();
                if (reader.TokenType == JsonTokenType.StartObject)
                {
                    if (JsonNode.Parse(ref reader) is JsonObject metaObj && metaObj.Count > 0)
                        metadata = Json.ToVariantMap(metaObj);
                }
                else reader.Skip();
            }
            else
            {
                reader.Read();
                reader.Skip();
            }
        }

        if (id.Length == 0) return null;
        var type = BlockTypes.FromName(typeName);
        var unknownType = typeName.Length > 0 &&
            !string.Equals(typeName, BlockTypes.Name(type), StringComparison.Ordinal);

        var block = new Block
        {
            Id = id,
            ParentId = parentId,
            Type = type,
            Text = text,
            HeadingLevel = type == BlockType.Heading ? (headingLevel >= 1 && headingLevel <= 6 ? headingLevel : 1) : 0,
            Metadata = metadata ?? new Dictionary<string, object?>(StringComparer.Ordinal)
        };
        block.StripPerWordColorSpans();
        if (unknownType) block.Metadata["originalType"] = typeName;
        return block;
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

    public string? CoverUrl => _coverUrl;
    public float CoverOffsetY => _coverOffsetY;
    public string? PageIcon => _pageIcon;
    public string? FontStyle => _fontStyle;
    public bool? SmallText => _smallText;
    public bool Locked => _locked;
    public bool PropertiesExpanded => _propertiesExpanded;
    public string? GridId => _gridId;
    public string? RowId => _rowId;
    public IReadOnlyDictionary<string, string> PageProperties => _pageProperties;

    public void SetGridId(string? gridId)
        => _gridId = string.IsNullOrWhiteSpace(gridId) ? null : gridId.Trim();

    public void SetRowId(string? rowId)
        => _rowId = string.IsNullOrWhiteSpace(rowId) ? null : rowId.Trim();

    public void SetCover(string? url, float offsetY = 0.5f)
    {
        _coverUrl = string.IsNullOrWhiteSpace(url) ? null : url.Trim();
        _coverOffsetY = float.IsFinite(offsetY) ? Math.Clamp(offsetY, 0f, 1f) : 0.5f;
    }

    public void SetCoverOffsetY(float offsetY) => _coverOffsetY = float.IsFinite(offsetY) ? Math.Clamp(offsetY, 0f, 1f) : 0.5f;

    public void SetPageIcon(string? icon)
        => _pageIcon = string.IsNullOrWhiteSpace(icon) ? null : icon.Trim();

    public void SetFontStyle(string? fontStyle)
        => _fontStyle = fontStyle is "serif" or "mono" or "default" ? fontStyle : null;

    public void SetSmallText(bool? smallText) => _smallText = smallText;

    public void SetLocked(bool locked) => _locked = locked;

    public void SetPropertiesExpanded(bool expanded) => _propertiesExpanded = expanded;

    public void SetPageProperty(string key, string? value)
    {
        if (string.IsNullOrWhiteSpace(key)) return;
        var trimmedKey = key.Trim();
        if (value is null) _pageProperties.Remove(trimmedKey);
        else _pageProperties[trimmedKey] = value;
    }
}
