using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace MicChain.EngineClient;

/// <summary>
/// Reads and re-names version 1 preset documents ({"version":1,"name":...,"chain":...}) on the
/// client, so a preset can be compared with the current chain, duplicated or renamed. The engine
/// still validates every document it imports.
/// </summary>
public static class PresetDocuments
{
    /// <summary>The engine capability that can delete presets and says when each was saved.</summary>
    public const string ManageCapability = "presets.manage.v1";

    internal const string LargeCapability = "presets.large.v1";
    private static readonly UTF8Encoding Utf8 = new(false, true);
    // These files are standalone JSON. Keep base64 '+' characters intact when renaming.
    private static readonly JsonSerializerOptions DocumentOptions = new()
    {
        WriteIndented = true,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    /// <summary>A preset file's text, without a byte order mark.</summary>
    public static async Task<string> ReadAsync(Stream stream, CancellationToken token = default)
    {
        using var copy = new MemoryStream();
        await stream.CopyToAsync(copy, token).ConfigureAwait(false);
        var (bytes, length) = (copy.GetBuffer(), (int)copy.Length);
        var start = bytes.AsSpan(0, length).StartsWith(Encoding.UTF8.Preamble) ? Encoding.UTF8.Preamble.Length : 0;
        return Utf8.GetString(bytes, start, length - start);
    }

    /// <summary>The chain in a preset document, or null when the text is not one.</summary>
    public static ChainConfig? Chain(string json)
    {
        try
        {
            using var document = JsonDocument.Parse(json);
            return document.RootElement.ValueKind == JsonValueKind.Object
                && document.RootElement.TryGetProperty("chain", out var chain)
                ? chain.Deserialize(EngineJsonContext.Default.ChainConfig) : null;
        }
        catch (JsonException) { return null; }
    }

    /// <summary>The name a preset document carries, or null when the text is not one.</summary>
    public static string? Name(string json)
    {
        try
        {
            using var document = JsonDocument.Parse(json);
            return document.RootElement.ValueKind == JsonValueKind.Object
                && document.RootElement.TryGetProperty("name", out var name) && name.ValueKind == JsonValueKind.String
                ? name.GetString() : null;
        }
        catch (JsonException) { return null; }
    }

    /// <summary>A new version 1 document holding <paramref name="chain"/>, as the engine writes one.</summary>
    public static string Create(string name, ChainConfig chain)
    {
        var root = new JsonObject
        {
            ["version"] = 1,
            ["name"] = name,
            ["chain"] = JsonSerializer.SerializeToNode(chain, EngineJsonContext.Default.ChainConfig),
        };
        return root.ToJsonString(DocumentOptions) + "\n";
    }

    /// <summary>
    /// The same document under another name: its version and chain, plugin state included, are
    /// kept as they were. Null when the text is not a JSON object.
    /// </summary>
    public static string? WithName(string json, string name)
    {
        try
        {
            if (JsonNode.Parse(json) is not JsonObject root) { return null; }
            root["name"] = name;
            return root.ToJsonString(DocumentOptions) + "\n";
        }
        catch (JsonException) { return null; }
    }
}
