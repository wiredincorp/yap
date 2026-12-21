namespace MicChain.App;

/// <summary>
/// A folder yap scans for plugins: a standard VST3/VST2 location, or one the user added.
/// <paramref name="Exists"/> is false for a folder that is not on disk.
/// </summary>
public sealed record PluginFolder(string Path, bool Standard, bool Exists = true)
{
    /// <summary>The last two parts of the path ("Common Files\VST3"), short enough for a narrow pane.</summary>
    public string Label => PluginFolders.Label(Path);
}

/// <summary>
/// The plugin folders yap scans and the plugins found in each. Additional folders
/// are kept in <see cref="UiPreferences.PluginPaths"/>, one per line, as before.
/// </summary>
public static class PluginFolders
{
    /// <summary>The standard folders, scanned whether or not the user added any.</summary>
    public static IReadOnlyList<string> StandardRoots()
    {
        var programs = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
        return new[]
        {
            System.IO.Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "Common", "VST3"),
            System.IO.Path.Combine(programs, "Common Files", "VST3"),
            // The usual VST2 folders: there is no single standard one.
            System.IO.Path.Combine(programs, "VSTPlugins"),
            System.IO.Path.Combine(programs, "Steinberg", "VSTPlugins"),
            System.IO.Path.Combine(programs, "Common Files", "VST2"),
            System.IO.Path.Combine(programs, "Common Files", "Steinberg", "VST2"),
        };
    }

    /// <summary>The folders the user added, from the preference text: one per line, blank lines and repeats left out.</summary>
    public static IReadOnlyList<string> Parse(string? pluginPaths) =>
        (pluginPaths ?? string.Empty).Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Select(p => p.TrimEnd('\r'))
            .Where(p => p.Length > 0)
            .DistinctBy(Normalize, StringComparer.OrdinalIgnoreCase)
            .ToList();

    /// <summary>The preference text with <paramref name="folder"/> added, unless it is already scanned.</summary>
    public static string WithFolder(string? pluginPaths, string folder, IEnumerable<string>? standard = null)
    {
        var folders = Parse(pluginPaths).ToList();
        var known = folders.Concat(standard ?? StandardRoots());
        if (!known.Any(f => Same(f, folder))) { folders.Add(folder.Trim()); }
        return string.Join('\n', folders);
    }

    /// <summary>The preference text without <paramref name="folder"/>.</summary>
    public static string WithoutFolder(string? pluginPaths, string folder) =>
        string.Join('\n', Parse(pluginPaths).Where(f => !Same(f, folder)));

    /// <summary>Every folder in scan order: the standard ones first, then the user's.</summary>
    public static IReadOnlyList<PluginFolder> All(string? pluginPaths, IEnumerable<string>? standard = null)
    {
        var roots = (standard ?? StandardRoots()).Select(p => new PluginFolder(p, true)).ToList();
        foreach (var path in Parse(pluginPaths))
        {
            if (!roots.Any(r => Same(r.Path, path))) { roots.Add(new PluginFolder(path, false)); }
        }
        return roots;
    }

    public static bool Same(string a, string b) => string.Equals(Normalize(a), Normalize(b), StringComparison.OrdinalIgnoreCase);

    /// <summary><paramref name="path"/> is <paramref name="folder"/> or inside it.</summary>
    public static bool Contains(string folder, string path)
    {
        var root = Normalize(folder);
        var file = Normalize(path);
        return root.Length > 0
            && file.StartsWith(root, StringComparison.OrdinalIgnoreCase)
            && (file.Length == root.Length || file[root.Length] == '\\');
    }

    /// <summary>The folder's own name, "VST3", and where it is, "Program Files\Common Files".</summary>
    public static (string Name, string Location) Split(string path)
    {
        var parts = Normalize(path).Split('\\', StringSplitOptions.RemoveEmptyEntries);
        return parts.Length switch
        {
            0 => (path, string.Empty),
            1 => (parts[0], string.Empty),
            2 => (parts[1], parts[0]),
            _ => (parts[^1], $"{parts[^3]}\\{parts[^2]}"),
        };
    }

    /// <summary>The last two parts of a path, such as "Common Files\VST3".</summary>
    public static string Label(string path)
    {
        var parts = Normalize(path).Split('\\', StringSplitOptions.RemoveEmptyEntries);
        return parts.Length switch
        {
            0 => path,
            1 => parts[0],
            _ => $"{parts[^2]}\\{parts[^1]}",
        };
    }

    private static string Normalize(string path) => path.Trim().Replace('/', '\\').TrimEnd('\\');
}

/// <summary>
/// Connects the folder lists in Add effect and Settings › Plugins to the window
/// that owns the preferences and runs scans. The window sets the actions and
/// reports the folders and the scan's progress; the views listen to <see cref="Changed"/>.
/// </summary>
public static class PluginFolderHost
{
    private static IReadOnlyList<PluginFolder> _folders = [];

    public static event EventHandler? Changed;

    /// <summary>Every folder yap scans, standard ones first.</summary>
    public static IReadOnlyList<PluginFolder> Folders => _folders;

    /// <summary>A scan is running.</summary>
    public static bool Scanning { get; private set; }

    /// <summary>What the scan is doing, or what it found last.</summary>
    public static string Status { get; private set; } = string.Empty;

    /// <summary>
    /// Opens a folder picker, adds the chosen folder and starts a scan. Returns the
    /// folder, or <c>null</c> if none was chosen. Unset until the window is ready.
    /// </summary>
    public static Func<Task<string?>>? AddFolder { get; set; }

    /// <summary>Stops scanning a folder the user added, and scans again so its plugins leave the list.</summary>
    public static Func<string, Task>? RemoveFolder { get; set; }

    /// <summary>Scans again; with a folder, every file in it is opened again, not only new and changed ones.</summary>
    public static Func<string?, Task>? Rescan { get; set; }

    public static void SetFolders(IReadOnlyList<PluginFolder> folders)
    {
        _folders = folders;
        Changed?.Invoke(null, EventArgs.Empty);
    }

    public static void SetScan(bool scanning, string status)
    {
        if (Scanning == scanning && Status == status) { return; }
        Scanning = scanning;
        Status = status;
        Changed?.Invoke(null, EventArgs.Empty);
    }
}
