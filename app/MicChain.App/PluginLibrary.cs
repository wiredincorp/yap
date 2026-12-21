using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;

namespace MicChain.App;

/// <summary>One channel layout of a plugin, such as "CLA-76 Mono" next to "CLA-76 Stereo".</summary>
public sealed record PluginVariant(string Label, PluginCatalogEntry Entry);

/// <summary>
/// A plugin as people think of it: one name, with its Mono, Stereo and
/// Mono-in/Stereo-out builds as variants. The first variant is the one yap adds.
/// </summary>
public sealed record PluginGroup(string Key, string Name, string Vendor, string SubCategories, IReadOnlyList<PluginVariant> Variants, bool Surround)
{
    public PluginVariant Preferred => Variants[0];

    /// <summary>
    /// Every file the plugin was found in, including builds that are not offered
    /// (a VST2 copy of a VST3 plugin), so a folder lists all the plugins inside it.
    /// </summary>
    public IReadOnlyList<string> Files { get; init; } = [];

    /// <summary><see cref="Files"/>, or the variants' files for a group made without them.</summary>
    public IEnumerable<string> AllFiles => Files.Count > 0 ? Files : Variants.Select(v => v.Entry.Path);
    public PluginVariant? Variant(string classId) => Variants.FirstOrDefault(v => v.Entry.ClassId == classId);
}

/// <summary>Turns the scanned effect classes into the plugins the library and the Add effect panel list.</summary>
public static partial class PluginLibrary
{
    // A mic chain is stereo: a build that takes mono and returns stereo suits a voice best,
    // then stereo, then mono (which yap feeds a mix of both sides).
    private static readonly (string Suffix, string Label)[] Layouts =
    [
        ("Mono/Stereo", "Mono in, stereo out"),
        ("Stereo", "Stereo"),
        ("Mono", "Mono"),
    ];

    [GeneratedRegex(@"\s(?<layout>Mono/Stereo|Stereo|Mono)$")]
    private static partial Regex LayoutSuffix();

    /// <summary>The last word names a surround format: 5.0, 5.1, 7.1, Quad, or a "Stereo/5.1"-style pair.</summary>
    [GeneratedRegex(@"(^|\s)\S*(5\.0|5\.1|7\.1|Quad)\S*$", RegexOptions.IgnoreCase)]
    private static partial Regex SurroundSuffix();

    /// <summary>
    /// Builds for surround speakers (5.1, 7.1, ambisonics). yap's chain is stereo,
    /// so they are kept out of the way unless asked for.
    /// </summary>
    public static bool IsSurround(PluginCatalogEntry entry) =>
        SurroundSuffix().IsMatch(entry.Name) || entry.Name.Contains("AmbiX", StringComparison.OrdinalIgnoreCase);

    /// <summary>The plugin name without its channel layout, and the layout's label if it has one.</summary>
    public static (string Name, string? Layout) SplitLayout(string name)
    {
        var match = LayoutSuffix().Match(name);
        if (!match.Success || match.Index == 0) { return (name, null); }
        var suffix = match.Groups["layout"].Value;
        return (name[..match.Index], Layouts.First(l => l.Suffix == suffix).Label);
    }

    /// <summary>The same key for every variant of a plugin, so favorites and hiding cover them all.</summary>
    public static string GroupKey(string vendor, string name) =>
        $"{vendor.Trim().ToUpperInvariant()}|{SplitLayout(name.Trim()).Name.ToUpperInvariant()}";

    public static string GroupKey(PluginCatalogEntry entry) => GroupKey(entry.Vendor, entry.Name);

    public static IReadOnlyList<PluginGroup> Group(IEnumerable<PluginCatalogEntry> entries) =>
        entries
            .DistinctBy(e => (e.Path.ToUpperInvariant(), e.ClassId.ToUpperInvariant()))
            .GroupBy(GroupKey)
            .Select(group =>
            {
                var variants = group
                    .Select(e => new PluginVariant(SplitLayout(e.Name).Layout ?? FileLayout(e.Path) ?? "Standard", e))
                    .OrderBy(v => Rank(v.Label))
                    // A plugin installed as both VST3 and VST2 is listed once, as VST3.
                    .ThenBy(v => IsVst2(v.Entry.ClassId))
                    // The same layout in two files (an old and a new version) keeps a stable order.
                    .ThenBy(v => v.Entry.Path, StringComparer.OrdinalIgnoreCase)
                    .DistinctBy(v => v.Label)
                    .ToList();
                var first = variants[0].Entry;
                return new PluginGroup(group.Key, SplitLayout(first.Name).Name, first.Vendor, first.SubCategories, variants, IsSurround(first))
                {
                    Files = group.Select(e => e.Path).Distinct(StringComparer.OrdinalIgnoreCase).ToList(),
                };
            })
            .OrderBy(g => g.Name, StringComparer.CurrentCultureIgnoreCase)
            .ToList();

    /// <summary>The plain build first, then the layouts best for a voice, then side-chain builds.</summary>
    private static int Rank(string label)
    {
        if (label == "Standard") { return -1; }
        var index = Array.FindIndex(Layouts, l => l.Label == label);
        return index < 0 ? Layouts.Length : index;
    }

    /// <summary>VST3 bundles and files, and VST2 modules (DLLs).</summary>
    public static bool IsPluginFile(string path) =>
        Path.GetExtension(path) is var extension
        && (extension.Equals(".vst3", StringComparison.OrdinalIgnoreCase) || extension.Equals(".dll", StringComparison.OrdinalIgnoreCase));

    /// <summary>
    /// The engine gives VST2 plugins class IDs that start with "VST2" in ASCII. A DLL
    /// is not enough to tell: some installers ship VST3 modules renamed to .dll.
    /// </summary>
    public static bool IsVst2(string classId) => classId.StartsWith("56535432", StringComparison.OrdinalIgnoreCase);

    /// <summary>"VST3" or "VST2", for a line under a plugin's name.</summary>
    public static string Format(string classId) => IsVst2(classId) ? "VST2" : "VST3";

    [GeneratedRegex(@"(?:\((?<tag>mono sc|mono|stereo|sc)\)|[ _](?<tag>mono|stereo))$", RegexOptions.IgnoreCase)]
    private static partial Regex FileLayoutSuffix();

    /// <summary>
    /// The layout a file's name gives when the plugin's own name does not: VST2 builds
    /// share one name and differ only by file, as in "Pro-C 2 (Mono).dll" or "rnnoise_mono.dll".
    /// </summary>
    public static string? FileLayout(string path)
    {
        var match = FileLayoutSuffix().Match(Path.GetFileNameWithoutExtension(path).Replace("_x64", "", StringComparison.OrdinalIgnoreCase));
        return match.Success
            ? match.Groups["tag"].Value.ToUpperInvariant() switch
            {
                "MONO" => "Mono",
                "STEREO" => "Stereo",
                "SC" => "Side chain",
                _ => "Mono, side chain",
            }
            : null;
    }

    /// <summary>"Dynamics · Mastering" from "Fx|Dynamics|Mastering".</summary>
    public static string Category(string subCategories)
    {
        var parts = subCategories.Split('|', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Where(p => !p.Equals("Fx", StringComparison.OrdinalIgnoreCase)).ToList();
        return parts.Count == 0 ? "Effect" : string.Join(" · ", parts.Take(2));
    }

    /// <summary>Every word of the search appears in the plugin's name, vendor, category, file or a variant.</summary>
    public static bool Matches(PluginGroup group, IReadOnlyList<string> words) =>
        words.All(word =>
            Has(group.Name, word)
            || Has(group.Vendor, word)
            || group.SubCategories.Contains(word, StringComparison.CurrentCultureIgnoreCase)
            || group.Variants.Any(v => v.Label.Contains(word, StringComparison.CurrentCultureIgnoreCase)
                || Has(Path.GetFileName(v.Entry.Path), word)));

    /// <summary>
    /// <paramref name="text"/> contains <paramref name="word"/>, also once spaces, dashes and
    /// dots are taken out of both: "tubetech" finds Tube-Tech and "proq" finds Pro-Q.
    /// </summary>
    public static bool Has(string text, string word) =>
        text.Contains(word, StringComparison.CurrentCultureIgnoreCase)
        || (Compact(word) is { Length: > 0 } compact && Compact(text).Contains(compact, StringComparison.CurrentCultureIgnoreCase));

    private static string Compact(string text) =>
        string.Concat(text.Where(c => c is not (' ' or '-' or '_' or '.')));

    public static string[] Words(string search) =>
        search.Split(' ', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
}

/// <summary>
/// What the user keeps track of in the plugin library: favorites, hidden
/// plugins, the ones used lately and the ones the last scan found new. Each is a
/// list of <see cref="PluginLibrary.GroupKey(PluginCatalogEntry)"/> keys.
/// </summary>
public sealed record PluginShelfState
{
    public const int RecentLimit = 6;

    public IReadOnlyList<string> Favorites { get; set; } = [];
    public IReadOnlyList<string> Hidden { get; set; } = [];
    public IReadOnlyList<string> Recent { get; set; } = [];
    public IReadOnlyList<string> New { get; set; } = [];

    public bool IsFavorite(string key) => Favorites.Contains(key);

    /// <summary>The same keys in the same order. Records compare lists by reference, so this compares contents.</summary>
    public bool SameAs(PluginShelfState other) =>
        Favorites.SequenceEqual(other.Favorites) && Hidden.SequenceEqual(other.Hidden)
        && Recent.SequenceEqual(other.Recent) && New.SequenceEqual(other.New);
    public bool IsHidden(string key) => Hidden.Contains(key);
    public bool IsNew(string key) => New.Contains(key);

    public PluginShelfState WithFavorite(string key, bool favorite) =>
        this with { Favorites = Toggle(Favorites, key, favorite), Hidden = favorite ? Toggle(Hidden, key, false) : Hidden };

    /// <summary>Hiding a plugin also takes it out of favorites, so it is gone from Add effect.</summary>
    public PluginShelfState WithHidden(string key, bool hidden) =>
        this with { Hidden = Toggle(Hidden, key, hidden), Favorites = hidden ? Toggle(Favorites, key, false) : Favorites };

    /// <summary>Most recent first, without repeats.</summary>
    public PluginShelfState WithUsed(string key) =>
        this with { Recent = (string[])[key, .. Recent.Where(k => k != key).Take(RecentLimit - 1)], New = Toggle(New, key, false) };

    /// <summary>After a scan: the plugins it found that were not in the library before.</summary>
    public PluginShelfState WithScan(IEnumerable<string> before, IEnumerable<string> after)
    {
        var known = before.ToHashSet();
        var found = after.Distinct().Where(k => !known.Contains(k)).ToList();
        // The first scan finds everything; calling all of it new says nothing.
        return this with { New = known.Count == 0 ? [] : found };
    }

    private static IReadOnlyList<string> Toggle(IReadOnlyList<string> keys, string key, bool on) =>
        on ? (keys.Contains(key) ? keys : (string[])[.. keys, key]) : keys.Where(k => k != key).ToList();
}

/// <summary>Loads and saves <see cref="PluginShelfState"/> beside the other preferences, and says when it changes.</summary>
public static class PluginShelf
{
    private static PluginShelfState? _state;

    public static event EventHandler? Changed;

    public static string FilePath => Path.Combine(Path.GetDirectoryName(UiPreferences.FilePath)!, "plugin-library.json");

    public static PluginShelfState State => _state ??= Load();

    public static void Update(Func<PluginShelfState, PluginShelfState> change)
    {
        var current = State;
        var next = change(current);
        if (next.SameAs(current)) { return; }
        _state = next;
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
            var temporary = FilePath + ".tmp";
            File.WriteAllText(temporary, JsonSerializer.Serialize(next, ShelfJson.Default.PluginShelfState));
            File.Move(temporary, FilePath, overwrite: true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
        Changed?.Invoke(null, EventArgs.Empty);
    }

    private static PluginShelfState Load()
    {
        try
        {
            return File.Exists(FilePath)
                ? JsonSerializer.Deserialize(File.ReadAllText(FilePath), ShelfJson.Default.PluginShelfState) ?? new()
                : new();
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException) { return new(); }
    }
}

/// <summary>
/// Which plugin files a scan must open again. A file whose module has the same
/// size and time as last scan gives the same effects, so its saved result is reused.
/// </summary>
public static class PluginScanCache
{
    /// <summary>The saved result of opening one plugin file.</summary>
    public sealed record Item(string Bundle, string Stamp, IReadOnlyList<PluginCatalogEntry> Effects, string? Problem);

    public static string FilePath => Path.Combine(Path.GetDirectoryName(UiPreferences.FilePath)!, "plugin-scan-cache.json");

    /// <summary>
    /// The module file a bundle loads, as the engine finds it: the file itself, or the
    /// first .vst3 file in Contents\x86_64-win. <c>null</c> for a bundle folder without
    /// one, which is what an uninstaller usually leaves behind.
    /// </summary>
    public static string? Module(string bundle)
    {
        if (File.Exists(bundle)) { return bundle; }
        var folder = Path.Combine(bundle, "Contents", "x86_64-win");
        try
        {
            return Directory.Exists(folder)
                ? Directory.EnumerateFiles(folder, "*.vst3").FirstOrDefault()
                : null;
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return null; }
    }

    /// <summary>Size and last write time of the module, or <c>null</c> for a leftover bundle folder.</summary>
    public static string? Stamp(string bundle)
    {
        if (Module(bundle) is not { } module) { return null; }
        try
        {
            var info = new FileInfo(module);
            return $"{info.Length}:{info.LastWriteTimeUtc.Ticks}:{Path.GetFileName(module)}";
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { return null; }
    }

    public static IReadOnlyList<Item> Load()
    {
        try
        {
            return File.Exists(FilePath)
                ? JsonSerializer.Deserialize(File.ReadAllText(FilePath), ShelfJson.Default.ItemArray) ?? []
                : [];
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException) { return []; }
    }

    public static void Save(IEnumerable<Item> items)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
        var temporary = FilePath + ".tmp";
        File.WriteAllText(temporary, JsonSerializer.Serialize(items.ToArray(), ShelfJson.Default.ItemArray));
        File.Move(temporary, FilePath, overwrite: true);
    }

    /// <summary>
    /// The saved result for a bundle whose module is unchanged. Files that failed are
    /// opened again, since an update or a licence may have fixed them.
    /// </summary>
    public static Item? Reusable(IReadOnlyDictionary<string, Item> cache, string bundle, string stamp) =>
        cache.TryGetValue(bundle, out var item) && item.Stamp == stamp && item.Problem is null ? item : null;

    public static Dictionary<string, Item> Index(IEnumerable<Item> items) =>
        items.GroupBy(i => i.Bundle, StringComparer.OrdinalIgnoreCase).ToDictionary(g => g.Key, g => g.Last(), StringComparer.OrdinalIgnoreCase);

    /// <summary>
    /// How the plugin files on disk differ from the last scan: files to open, and
    /// files that are gone. Leftover folders count as neither.
    /// </summary>
    public static (IReadOnlyList<string> Changed, IReadOnlyList<string> Removed) Compare(
        IReadOnlyDictionary<string, Item> cache, IReadOnlyList<(string Bundle, string? Stamp)> onDisk)
    {
        var changed = onDisk.Where(f => f.Stamp is { } stamp && Reusable(cache, f.Bundle, stamp) is null
            // A file that failed last time with the same module stays a known problem, not news.
            && !(cache.TryGetValue(f.Bundle, out var old) && old.Stamp == stamp))
            .Select(f => f.Bundle).ToList();
        var present = onDisk.Select(f => f.Bundle).ToHashSet(StringComparer.OrdinalIgnoreCase);
        var removed = cache.Keys.Where(k => !present.Contains(k)).ToList();
        return (changed, removed);
    }
}

/// <summary>Why a plugin file could not be opened, in words that suggest what to do.</summary>
public static class PluginScanProblem
{
    /// <param name="exitCode">The inspector's exit code; Windows crash codes arrive negative.</param>
    /// <param name="error">What the inspector wrote to standard error.</param>
    public static string Describe(int exitCode, string error)
    {
        var detail = error.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).LastOrDefault() ?? string.Empty;
        var crash = (uint)exitCode switch
        {
            0xC0000005 => "crashed while opening (it read memory it does not own)",
            0xC0000409 => "crashed while opening (it stopped itself after a memory error)",
            0xC000001D => "crashed while opening (it needs a newer processor feature)",
            0xC0000135 => "needs a DLL that is not installed, often a Visual C++ runtime. Reinstalling the plugin usually fixes this",
            0xC0000139 or 0xC0000142 => "could not start one of its DLLs. Reinstalling the plugin usually fixes this",
            0xC00000FD => "crashed while opening (stack overflow)",
            >= 0xC0000000 => $"crashed while opening (code 0x{(uint)exitCode:X8})",
            _ => null,
        };
        if (crash is not null) { return crash; }
        if (Has(detail, "os error 126") || Has(detail, "module could not be found"))
        {
            return "needs a DLL that is not installed, often a Visual C++ runtime. Reinstalling the plugin usually fixes this";
        }
        if (Has(detail, "os error 193")) { return "is not a 64-bit Windows plugin, so yap cannot load it"; }
        if (Has(detail, "No Windows x64 VST3 module")) { return "has no 64-bit Windows build inside its bundle"; }
        if (Has(detail, "No plugin factory")) { return "is not a VST3 plugin, although its name ends in .vst3"; }
        if (Has(detail, "No VST entry point")) { return "is not a VST plugin: it has neither a VST3 nor a VST2 entry point. Some plugins keep a helper DLL like this beside the real one"; }
        if (Has(detail, "VST2 shell")) { return "is a VST2 shell (like WaveShell), which yap cannot open. Use its VST3 version instead"; }
        if (Has(detail, "VST2 plugin did not start")) { return "did not start. It may need its licence activated, or a file it uses is missing"; }
        if (Has(detail, "os error 2") || Has(detail, "os error 3"))
        {
            return "is missing a file it needs. Reinstalling the plugin usually fixes this";
        }
        if (Has(detail, "os error 5")) { return "could not be read: Windows denied access to it"; }
        return detail.Length == 0 ? $"could not be opened (exit code {exitCode})" : $"could not be opened: {detail}";
    }

    private static bool Has(string text, string part) => text.Contains(part, StringComparison.OrdinalIgnoreCase);
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase, WriteIndented = true)]
[JsonSerializable(typeof(PluginShelfState))]
[JsonSerializable(typeof(PluginScanCache.Item[]))]
internal sealed partial class ShelfJson : JsonSerializerContext;
