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
        return root.ToJsonString(new JsonSerializerOptions { WriteIndented = true }) + "\n";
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
            return root.ToJsonString(new JsonSerializerOptions { WriteIndented = true }) + "\n";
        }
        catch (JsonException) { return null; }
    }
}
