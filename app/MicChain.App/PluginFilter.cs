using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Where an effect comes from, or a shortcut list, for the Show filter.</summary>
public enum EffectSource { All, BuiltIn, Vst3, Vst2, Favorites, Recent }

/// <summary>
/// The filters beside the search in Add effect and the plugin library. <c>null</c>
/// means "any". <see cref="Folder"/> is a folder path or <see cref="PluginFilter.BuiltInFolder"/>.
/// </summary>
public sealed record EffectFilter(string? Folder = null, EffectSource Source = EffectSource.All, string? Vendor = null, string? Category = null)
{
    public bool IsDefault => Folder is null && Source == EffectSource.All && Vendor is null && Category is null;
}

/// <summary>Vendors, categories and folders of effects, and whether an effect passes the filters.</summary>
public static class PluginFilter
{
    /// <summary>The folder list's entry for yap's own effects, which live in no folder.</summary>
    public const string BuiltInFolder = "\u0001built-in";

    /// <summary>The vendor name built-in effects are listed under.</summary>
    public const string BuiltInVendor = "yap";

    public const string UnknownVendor = "Unknown vendor";
    public const string Uncategorized = "Other";

    public static readonly IReadOnlyList<(EffectSource Source, string Label)> Sources = new (EffectSource Source, string Label)[]
    {
        (EffectSource.All, "All types"),
        (EffectSource.BuiltIn, "Built-in"),
        (EffectSource.Vst3, "VST3"),
        (EffectSource.Vst2, "VST2"),
        (EffectSource.Favorites, "Favorites"),
        (EffectSource.Recent, "Recently used"),
    };

    /// <summary>Sub-category words that describe a channel layout or a processing mode, not what the effect does.</summary>
    private static readonly HashSet<string> NotCategories = new(StringComparer.OrdinalIgnoreCase)
    {
        "Fx", "Mono", "Stereo", "Surround", "Ambisonics", "Up-Downmix", "OnlyRT", "OnlyOfflineProcess",
        "NoOfflineProcess", "OnlyARA", "Network",
    };

    /// <summary>"Dynamics" and "Mastering" from "Fx|Dynamics|Mastering"; "Other" when there is nothing else.</summary>
    public static IReadOnlyList<string> Categories(string subCategories)
    {
        var parts = subCategories.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Where(p => !NotCategories.Contains(p))
            .Select(Tidy)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();
        return parts.Count == 0 ? [Uncategorized] : parts;
    }

    /// <summary>The category a built-in effect is filed under, matching the VST3 names.</summary>
    public static string Category(EffectKind kind) => kind switch
    {
        EffectKind.HighPass => "Filter",
        EffectKind.Equalizer => "EQ",
        EffectKind.Gate or EffectKind.Compressor or EffectKind.Limiter => "Dynamics",
        EffectKind.NoiseSuppression => "Restoration",
        _ => "Tools",
    };

    public static string Vendor(string vendor) => string.IsNullOrWhiteSpace(vendor) ? UnknownVendor : vendor.Trim();

    /// <summary>"Eq" and "EQ" are one category; "pitch shift" becomes "Pitch Shift".</summary>
    private static string Tidy(string part) =>
        part.Equals("EQ", StringComparison.OrdinalIgnoreCase) ? "EQ"
        : part.Length == 0 ? part
        : string.Join(' ', part.Split(' ', StringSplitOptions.RemoveEmptyEntries).Select(w => char.ToUpperInvariant(w[0]) + w[1..]));

    /// <summary>A plugin passes every filter that is set.</summary>
    public static bool Matches(PluginGroup group, EffectFilter filter, PluginShelfState shelf)
    {
        if (filter.Folder is { } folder
            && (folder == BuiltInFolder || !group.AllFiles.Any(file => PluginFolders.Contains(folder, file)))) { return false; }
        var source = filter.Source switch
        {
            EffectSource.BuiltIn => false,
            EffectSource.Vst3 => group.Variants.Any(v => !PluginLibrary.IsVst2(v.Entry.ClassId)),
            EffectSource.Vst2 => group.Variants.Any(v => PluginLibrary.IsVst2(v.Entry.ClassId)),
            EffectSource.Favorites => shelf.IsFavorite(group.Key),
            EffectSource.Recent => shelf.Recent.Contains(group.Key),
            _ => true,
        };
        return source
            && (filter.Vendor is null || string.Equals(Vendor(group.Vendor), filter.Vendor, StringComparison.CurrentCultureIgnoreCase))
            && (filter.Category is null || Categories(group.SubCategories).Contains(filter.Category, StringComparer.OrdinalIgnoreCase));
    }

    /// <summary>A built-in effect passes every filter that is set.</summary>
    public static bool Matches(EffectKind kind, EffectFilter filter) =>
        (filter.Folder is null or BuiltInFolder)
        && (filter.Source is EffectSource.All or EffectSource.BuiltIn)
        && (filter.Vendor is null || filter.Vendor == BuiltInVendor)
        && (filter.Category is null || string.Equals(Category(kind), filter.Category, StringComparison.OrdinalIgnoreCase));

    /// <summary>The vendors to offer, most plugins first, then by name.</summary>
    public static IReadOnlyList<string> Vendors(IEnumerable<PluginGroup> groups, bool builtIns) =>
        groups.GroupBy(g => Vendor(g.Vendor), StringComparer.CurrentCultureIgnoreCase)
            .Select(g => g.Key)
            .Concat(builtIns ? new[] { BuiltInVendor } : Array.Empty<string>())
            .Distinct(StringComparer.CurrentCultureIgnoreCase)
            .OrderBy(v => v == UnknownVendor)
            .ThenBy(v => v, StringComparer.CurrentCultureIgnoreCase)
            .ToList();

    /// <summary>The categories to offer, alphabetically with "Other" last.</summary>
    public static IReadOnlyList<string> AllCategories(IEnumerable<PluginGroup> groups, IEnumerable<EffectKind> builtIns) =>
        groups.SelectMany(g => Categories(g.SubCategories))
            .Concat(builtIns.Select(Category))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .OrderBy(c => c == Uncategorized)
            .ThenBy(c => c, StringComparer.CurrentCultureIgnoreCase)
            .ToList();

    /// <summary>How many of the plugins each folder holds. A plugin in a folder inside another counts for both.</summary>
    public static IReadOnlyList<int> FolderCounts(IReadOnlyList<PluginGroup> groups, IReadOnlyList<PluginFolder> folders) =>
        folders.Select(f => groups.Count(g => g.AllFiles.Any(file => PluginFolders.Contains(f.Path, file)))).ToList();
}
