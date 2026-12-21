namespace MicChain.App;

/// <summary>The plugin folders yap scans: adding one with a folder picker, removing it, and rescanning one.</summary>
public sealed partial class MainWindow
{
    /// <summary>Settings › Plugins: room for the folder pane beside a library with vendor and type columns.</summary>
    private const double PluginSettingsColumnWidth = 1100;

    private void SetUpPluginFolders()
    {
        PluginFolderHost.AddFolder = AddPluginFolderAsync;
        PluginFolderHost.RemoveFolder = RemovePluginFolderAsync;
        PluginFolderHost.Rescan = folder => ScanPluginsAsync(everything: false, reopenFolder: folder);
        // When yap becomes active, allow the engine process to claim foreground
        // for TrackPopupMenu and popup menus inside embedded plugin editors.
        Activated += (_, e) =>
        {
            if (e.WindowActivationState != Microsoft.UI.Xaml.WindowActivationState.Deactivated
                && _engine is { } engine && !_closed)
            {
                AllowSetForegroundWindow(engine.Info.Pid);
            }
        };
        ShowPluginFolders();
    }

    /// <summary>Tells the folder lists what yap scans now. Missing folders are marked rather than dropped.</summary>
    private void ShowPluginFolders() =>
        PluginFolderHost.SetFolders(PluginFolders.All(_preferences.PluginPaths)
            .Select(f => f with { Exists = SafeExists(f.Path) }).ToList());

    private static bool SafeExists(string path)
    {
        try { return Directory.Exists(path); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException) { return false; }
    }

    /// <summary>
    /// Asks for a folder, adds it to the ones yap scans and starts the usual scan,
    /// which opens each new file in its own inspector process, never in the live engine.
    /// </summary>
    private async Task<string?> AddPluginFolderAsync()
    {
        if (_scanning) { return null; }
        string? path;
        EffectsEditor.SetOverlayOpen(true);
        try
        {
            var picker = new Microsoft.Windows.Storage.Pickers.FolderPicker(AppWindow.Id)
            {
                CommitButtonText = "Add folder",
                SuggestedStartLocation = Microsoft.Windows.Storage.Pickers.PickerLocationId.ComputerFolder,
            };
            path = (await picker.PickSingleFolderAsync())?.Path;
        }
        catch (Exception error) when (error is System.Runtime.InteropServices.COMException or InvalidOperationException or UnauthorizedAccessException)
        {
            ShowSettingsResult($"The folder picker could not open: {error.Message}");
            return null;
        }
        finally { EffectsEditor.SetOverlayOpen(false); }
        if (string.IsNullOrWhiteSpace(path)) { return null; }
        var known = PluginFolders.All(_preferences.PluginPaths).FirstOrDefault(f => PluginFolders.Same(f.Path, path));
        if (known is null)
        {
            _preferences = _preferences with { PluginPaths = PluginFolders.WithFolder(_preferences.PluginPaths, path) };
            SavePreferences();
            ShowPluginFolders();
        }
        // The scan reports its progress to the folder lists; nothing waits for it here.
        _ = ScanPluginsAsync(everything: false);
        return known?.Path ?? path;
    }

    private async Task RemovePluginFolderAsync(string folder)
    {
        if (_scanning) { return; }
        _preferences = _preferences with { PluginPaths = PluginFolders.WithoutFolder(_preferences.PluginPaths, folder) };
        SavePreferences();
        ShowPluginFolders();
        // A scan without the folder drops its plugins from the library. Chains that use them keep them.
        await ScanPluginsAsync(everything: false);
    }
}
