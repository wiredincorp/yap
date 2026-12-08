using System.Text.Json;
using System.Text.Json.Serialization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>An effect class found by the last plugin scan.</summary>
public sealed record PluginCatalogEntry(string Path, string ClassId, string Name, string Vendor, string SubCategories)
{
    public PluginRef ToPluginRef() => new()
    {
        // Each effect added to the chain is its own instance.
        Id = Guid.NewGuid().ToString("N"),
        Path = Path,
        ClassId = ClassId,
        Name = Name,
        Vendor = Vendor,
    };
}

/// <summary>Effects found by the plugin scan, saved between sessions.</summary>
public static class PluginCatalog
{
    private static string FilePath => System.IO.Path.Combine(System.IO.Path.GetDirectoryName(UiPreferences.FilePath)!, "plugin-scan.json");

    public static IReadOnlyList<PluginCatalogEntry> Load()
    {
        try
        {
            return File.Exists(FilePath)
                ? JsonSerializer.Deserialize(File.ReadAllText(FilePath), CatalogJson.Default.PluginCatalogEntryArray) ?? []
                : [];
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException)
        {
            return [];
        }
    }

    public static void Save(IReadOnlyList<PluginCatalogEntry> entries)
    {
        Directory.CreateDirectory(System.IO.Path.GetDirectoryName(FilePath)!);
        var temporary = FilePath + ".tmp";
        File.WriteAllText(temporary, JsonSerializer.Serialize(entries.ToArray(), CatalogJson.Default.PluginCatalogEntryArray));
        File.Move(temporary, FilePath, overwrite: true);
    }

    /// <summary>
    /// Audio effect classes in one inspector report. Instruments are left out:
    /// yap processes a microphone, so a plugin needs an audio input.
    /// </summary>
    public static IEnumerable<PluginCatalogEntry> Effects(string bundle, JsonElement report)
    {
        var factoryVendor = report.TryGetProperty("vendor", out var vendor) ? vendor.GetString() ?? "" : "";
        foreach (var item in report.GetProperty("classes").EnumerateArray())
        {
            if (item.GetProperty("category").GetString() != "Audio Module Class") { continue; }
            var sub = item.TryGetProperty("subCategories", out var subCategories) ? subCategories.GetString() ?? "" : "";
            if (IsInstrument(sub)) { continue; }
            var classVendor = item.TryGetProperty("vendor", out var v) ? v.GetString() : null;
            yield return new PluginCatalogEntry(bundle, item.GetProperty("id").GetString() ?? "",
                item.GetProperty("name").GetString() ?? System.IO.Path.GetFileNameWithoutExtension(bundle),
                string.IsNullOrWhiteSpace(classVendor) ? factoryVendor : classVendor, sub);
        }
    }

    /// <summary>First-load records by plugin file and class, for the library's "tested" line.</summary>
    public static IReadOnlyDictionary<string, PluginCompatibility> CompatibilityIndex(IEnumerable<PluginCompatibility> records) =>
        records.GroupBy(r => CompatibilityKey(r.Path, r.ClassId)).ToDictionary(g => g.Key, g => g.Last());

    /// <summary>What the library shows under an effect yap has loaded before, or <c>null</c>.</summary>
    public static string? CompatibilityLine(PluginCatalogEntry entry, IReadOnlyDictionary<string, PluginCompatibility> index) =>
        index.TryGetValue(CompatibilityKey(entry.Path, entry.ClassId), out var record) ? $"First load: {record.Summary}" : null;

    private static string CompatibilityKey(string path, string classId) =>
        $"{path.Replace('/', '\\').ToUpperInvariant()}|{classId.ToUpperInvariant()}";

    /// <summary>`Instrument` anywhere in the sub-categories, unless it is also an effect.</summary>
    public static bool IsInstrument(string subCategories)
    {
        var parts = subCategories.Split('|', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        return parts.Contains("Instrument", StringComparer.OrdinalIgnoreCase)
            && !parts.Contains("Fx", StringComparer.OrdinalIgnoreCase);
    }
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase, WriteIndented = true)]
[JsonSerializable(typeof(PluginCatalogEntry[]))]
internal sealed partial class CatalogJson : JsonSerializerContext;
