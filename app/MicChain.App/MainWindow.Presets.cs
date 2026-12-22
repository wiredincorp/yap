using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace MicChain.App;

// Mic chain presets: one chip on the Mic page and one on the Mixer toolbar, both showing the
// active preset and an orange dot while the sound differs from it, and one popover to load,
// revert, save, save as new, import, export, rename, duplicate and delete. Ctrl+S saves to the
// active preset (or opens Save as new on a built-in or none); Ctrl+Shift+S opens Save as new.
// The documents stay version 1 JSON, so old exports import unchanged.
public sealed partial class MainWindow
{
    private IReadOnlyList<string> _presetNames = [];
    private IReadOnlyDictionary<string, long>? _presetModified;
    private ActivePreset? _activePreset;
    private sealed record ActivePreset(string Name, bool Starter);
    private const string BuiltInPresetPrefix = "built-in:";

    /// <summary>The chain the active preset holds, to tell whether the sound changed; null while unknown.</summary>
    private ChainConfig? _presetBaseline;
    private IReadOnlyList<string> _presetChanges = [];
    private bool _presetDirtyQueued;
    private readonly PresetPanel _presetPanel = new();
    private readonly Flyout _presetFlyout = new() { Placement = FlyoutPlacementMode.BottomEdgeAlignedLeft, ShouldConstrainToRootBounds = true };
    private readonly List<PresetChip> _presetChips = [];
    private readonly List<Button> _presetSaveButtons = [];
    private Microsoft.UI.Xaml.Media.Brush? _presetCardBackground;

    private void SetPresetCardBackground(Microsoft.UI.Xaml.Media.Brush brush)
    {
        _presetCardBackground = brush;
        ApplyPresetFlyoutStyle();
    }

    private void ApplyPresetFlyoutStyle()
    {
        var style = new Style(typeof(FlyoutPresenter));
        if (Application.Current.Resources.TryGetValue("DefaultFlyoutPresenterStyle", out var baseStyle) && baseStyle is Style parent)
        {
            style.BasedOn = parent;
        }
        style.Setters.Add(new Setter(FrameworkElement.MaxWidthProperty, 420.0));
        style.Setters.Add(new Setter(Control.PaddingProperty, new Thickness(16, 14, 16, 14)));
        style.Setters.Add(new Setter(Control.CornerRadiusProperty, new CornerRadius(12)));
        style.Setters.Add(new Setter(Control.BorderThicknessProperty, new Thickness(0)));
        if (_presetCardBackground is not null)
        {
            style.Setters.Add(new Setter(Control.BackgroundProperty, _presetCardBackground));
        }
        _presetFlyout.FlyoutPresenterStyle = style;
    }

    private void SetUpPresets()
    {
        _presetFlyout.Content = _presetPanel;
        ApplyPresetFlyoutStyle();
        _presetFlyout.Opening += (_, _) =>
        {
            EffectsEditor.SetOverlayOpen(true);
            _presetPanel.RequestedTheme = Root.ActualTheme;
            _presetPanel.Fit(Root.ActualWidth, Root.ActualHeight);
            UpdatePresetPanel();
            _ = RefreshPresetsAsync();
        };
        _presetFlyout.Opened += (_, _) => _presetPanel.InitialFocus.Focus(FocusState.Programmatic);
        _presetFlyout.Closed += (_, _) => { EffectsEditor.SetOverlayOpen(false); _presetPanel.Reset(); };
        _presetPanel.LoadRequested += name => { _presetFlyout.Hide(); _ = LoadPresetAsync(name); };
        _presetPanel.StarterRequested += starter => { _presetFlyout.Hide(); _ = LoadStarterAsync(starter); };
        _presetPanel.RevertRequested += () => _ = RevertPresetAsync();
        _presetPanel.SaveRequested += () => _ = SavePresetAsync();
        _presetPanel.SaveAsRequested += (name, start, starter) => _ = SavePresetAsAsync(name, start, starter);
        _presetPanel.ImportRequested += () => _ = ImportPresetFileAsync();
        _presetPanel.ExportRequested += name => _ = ExportPresetFileAsync(name);
        _presetPanel.RenameRequested += (from, to) => _ = RenamePresetAsync(from, to);
        _presetPanel.DuplicateRequested += name => _ = DuplicatePresetAsync(name);
        _presetPanel.DeleteRequested += name => _ = DeletePresetAsync(name);

        // The Mic page's chip keeps the old automation ID, so scripts still find it.
        PresetHeaderSlot.Children.Add(PresetRow("PresetChoice", "SavePresetQuick", PresetHeaderSlot));
        _channelsView!.PresetSlot.Content = PresetRow("MixerPresetChoice", "MixerSavePreset", null);

        var save = new Microsoft.UI.Xaml.Input.KeyboardAccelerator { Key = Windows.System.VirtualKey.S, Modifiers = Windows.System.VirtualKeyModifiers.Control };
        save.Invoked += (sender, e) => { if (PresetShortcutsAllowed()) { e.Handled = true; _ = SavePresetAsync(); } };
        Root.KeyboardAccelerators.Add(save);
        var saveAs = new Microsoft.UI.Xaml.Input.KeyboardAccelerator
        {
            Key = Windows.System.VirtualKey.S,
            Modifiers = Windows.System.VirtualKeyModifiers.Control | Windows.System.VirtualKeyModifiers.Shift,
        };
        saveAs.Invoked += (_, e) => { if (PresetShortcutsAllowed()) { e.Handled = true; OpenPresets(saveAs: true); } };
        Root.KeyboardAccelerators.Add(saveAs);
        _chain.Replaced += _ => QueuePresetDirty();
        EffectsEditor.DraftEdited += (_, _) => QueuePresetDirty();
        ShowActivePreset(_activePreset);
    }

    /// <summary>The chip takes the spare width. Keep the shortcut in the Save tooltip.</summary>
    private Grid PresetRow(string chipId, string saveId, Panel? stretch)
    {
        var chip = new PresetChip(chipId);
        chip.Button.Click += (_, _) => OpenPresets(saveAs: false, chip.Button);
        _presetChips.Add(chip);
        var save = PresetPanel.ActionButton("Save");
        save.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetAutomationId(save, saveId);
        AutomationProperties.SetName(save, "Save preset");
        save.Click += (_, _) => _ = SavePresetAsync();
        _presetSaveButtons.Add(save);
        var grid = new Grid { ColumnSpacing = 8, VerticalAlignment = VerticalAlignment.Center };
        if (stretch is null)
        {
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            chip.MaxWidth = 260;
        }
        else
        {
            grid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        }
        grid.Children.Add(chip);
        grid.Children.Add(save); Grid.SetColumn(save, 1);
        // Very narrow rows still offer Save inside the picker.
        grid.SizeChanged += (_, e) =>
        {
            var width = e.NewSize.Width;
            var showSave = width >= 194;
            save.Visibility = showSave ? Visibility.Visible : Visibility.Collapsed;
            if (stretch is null)
            {
                var reserve = showSave ? 78 : 8;
                chip.MaxWidth = Math.Clamp(width - reserve, 88, 260);
            }
        };
        return grid;
    }

    private bool PresetShortcutsAllowed() =>
        !_closed && !_guide.IsOpen && !_palette.IsOpen && SettingsSurface.Visibility != Visibility.Visible && _engine is not null && !_busy
        && !(_presetFlyout.IsOpen && _presetPanel.SheetOpen);

    /// <summary>Opens the preset popover from the chip on the current page; <paramref name="saveAs"/> opens Save as new.</summary>
    private void OpenPresets(bool saveAs, FrameworkElement? from = null)
    {
        ShowMixer();
        from ??= _page == MixerPage.Channels && _channelsView?.ShownEditor is null
            ? _presetChips.ElementAtOrDefault(1)?.Button
            : _presetChips.FirstOrDefault(c => c.Button.ActualWidth > 0 && c.Button.XamlRoot is not null)?.Button;
        if (from is null || from.ActualWidth <= 0) { from = (FrameworkElement?)_presetChips.FirstOrDefault(c => c.Button.ActualWidth > 0)?.Button ?? MixerSurface; }
        UpdatePresetPanel();
        if (saveAs) { _presetPanel.OpenSaveAs(); }
        if (!_presetFlyout.IsOpen) { _presetFlyout.ShowAt(from); }
    }

    private void ClosePresets() { if (_presetFlyout.IsOpen) { _presetFlyout.Hide(); } }

    private void ShowPresets(PresetList presets)
    {
        _presetNames = presets.Names;
        _presetModified = presets.Modified;
        // A saved preset that was deleted or renamed elsewhere is no longer the one loaded.
        if (_activePreset is { Starter: false } active && !presets.Names.Contains(active.Name)) { ShowActivePreset(null); }
        UpdatePresetPanel();
    }

    /// <summary>The preset last loaded or saved, shown on the chips and kept for next time.</summary>
    private void ShowActivePreset(ActivePreset? preset, ChainConfig? baseline = null)
    {
        var changed = _activePreset != preset;
        _activePreset = preset;
        if (changed || baseline is not null) { _presetBaseline = baseline; }
        if (preset is { Starter: true } starter && _presetBaseline is null) { _presetBaseline = StarterPresets.All.FirstOrDefault(s => s.Name == starter.Name)?.Chain; }
        UpdateOverview();
        var stored = preset is null ? null : preset.Starter ? BuiltInPresetPrefix + preset.Name : preset.Name;
        if (_preferences.Preset != stored) { _preferences = _preferences with { Preset = stored }; SavePreferences(); }
        QueueSetupGuideRefresh();
        UpdatePresetDirty();
    }

    /// <summary>Refreshes the preset list when opening the popover, in case another client changed it.</summary>
    private async Task RefreshPresetsAsync()
    {
        if (_busy || _closed || _engine is not { } engine) { return; }
        try
        {
            var list = await engine.ListPresetsAsync(_lifetime.Token);
            if (!_closed && ReferenceEquals(_engine, engine)) { ShowPresets(list); }
        }
        catch (Exception e) when (IsConnectionError(e)) { }
    }

    /// <summary>A saved preset's chain, from its document, for comparing after a restart.</summary>
    private async Task LoadPresetBaselineAsync(EngineConnection engine)
    {
        if (_activePreset is not { Starter: false } active || _presetBaseline is not null) { return; }
        try
        {
            var document = await engine.ExportPresetAsync(active.Name, _lifetime.Token);
            if (_activePreset == active && PresetDocuments.Chain(document.Json) is { } chain) { _presetBaseline = chain; UpdatePresetDirty(); }
        }
        catch (Exception e) when (IsConnectionError(e)) { }
    }

    private void QueuePresetDirty()
    {
        if (_presetDirtyQueued) { return; }
        _presetDirtyQueued = true;
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () => { _presetDirtyQueued = false; UpdatePresetDirty(); });
    }

    /// <summary>Compares the chain being edited with the active preset's and shows the result on the chips.</summary>
    private void UpdatePresetDirty()
    {
        if (_closed) { return; }
        _presetChanges = _activePreset is not null && _presetBaseline is { } baseline && _engine is not null
            ? PresetDiff.Changes(baseline, _chain.Draft) : [];
        foreach (var chip in _presetChips) { chip.Show(_activePreset?.Name, _activePreset?.Starter == true, _presetChanges.Count > 0); }
        foreach (var save in _presetSaveButtons)
        {
            var saved = _activePreset is { Starter: false };
            ToolTipService.SetToolTip(save, saved ? $"Save the current sound to {_activePreset!.Name} (Ctrl+S)" : "Save the current sound as a new preset (Ctrl+S)");
        }
        if (_presetFlyout.IsOpen) { UpdatePresetPanel(); }
    }

    private void UpdatePresetPanel() => _presetPanel.Show(new(_presetNames, _presetModified, _activePreset?.Name, _activePreset?.Starter == true,
        _presetChanges, _engine is not null && !_busy, _engine?.Info.Capabilities?.Contains(PresetDocuments.ManageCapability) == true));

    private void SetPresetControlsEnabled(bool enabled)
    {
        foreach (var chip in _presetChips) { chip.Button.IsEnabled = enabled; }
        foreach (var save in _presetSaveButtons) { save.IsEnabled = enabled; }
        if (_presetFlyout.IsOpen) { UpdatePresetPanel(); }
    }

    /// <summary>
    /// Your presets first, then the built-in ones in a submenu, then saving and managing.
    /// For the yap menu.
    /// </summary>
    private void AddPresetItems(IList<MenuFlyoutItemBase> items, string group)
    {
        var connected = _engine is not null && !_busy;
        foreach (var name in _presetNames)
        {
            var presetName = name;
            var item = new RadioMenuFlyoutItem { Text = presetName, GroupName = group, IsChecked = _activePreset is { Starter: false } a && a.Name == presetName, IsEnabled = connected };
            item.Click += async (_, _) => await LoadPresetAsync(presetName);
            items.Add(item);
        }
        if (_presetNames.Count == 0)
        {
            items.Add(new MenuFlyoutItem { Text = "No saved presets yet", IsEnabled = false });
        }
        var builtIn = new MenuFlyoutSubItem { Text = "Built-in", Icon = new FontIcon { Glyph = "\uE734" }, IsEnabled = connected };
        foreach (var starter in StarterPresets.All)
        {
            var choice = starter;
            var item = new RadioMenuFlyoutItem { Text = choice.Name, GroupName = group + "BuiltIn", IsChecked = _activePreset is { Starter: true } a && a.Name == choice.Name };
            ToolTipService.SetToolTip(item, choice.Description);
            item.Click += async (_, _) => await LoadStarterAsync(choice);
            builtIn.Items.Add(item);
        }
        items.Add(new MenuFlyoutSeparator());
        items.Add(builtIn);
        items.Add(new MenuFlyoutSeparator());
        var save = new MenuFlyoutItem { Text = _activePreset is { Starter: false } active ? $"Save to {active.Name}" : "Save as new preset…", Icon = new FontIcon { Glyph = "\uE74E" }, IsEnabled = connected, KeyboardAcceleratorTextOverride = "Ctrl+S" };
        save.Click += (_, _) => _ = SavePresetAsync();
        items.Add(save);
        var manage = new MenuFlyoutItem { Text = "Presets…", Icon = new FontIcon { Glyph = "\uE8F1" } };
        manage.Click += (_, _) => OpenPresets(saveAs: false);
        items.Add(manage);
    }

    // ---- Commands -----------------------------------------------------------------------

    /// <summary>The engine saves its own chain; an edit still in the debounce goes first.</summary>
    private async Task ApplyPendingChainNowAsync(EngineConnection engine)
    {
        if (_chain.IsDirty && await _chain.ApplyAsync(chain => engine.SetChainAsync(chain, _lifetime.Token), immediately: true) is { } applied)
        {
            _state = applied;
        }
    }

    /// <summary>Ctrl+S: saves over the active preset; a built-in or no preset opens Save as new.</summary>
    private async Task SavePresetAsync()
    {
        if (_activePreset is not { Starter: false } active) { OpenPresets(saveAs: true); return; }
        await RunCommandAsync(async engine =>
        {
            try
            {
                await ApplyPendingChainNowAsync(engine);
                ShowPresets(await engine.SavePresetAsync(active.Name, _lifetime.Token));
                ShowActivePreset(active, _chain.Draft);
                _presetPanel.ShowResult($"Saved {active.Name}.");
                ShowChainMessage($"Saved {active.Name}.");
            }
            catch (EngineException error) when (error.Code == "invalid_params")
            {
                var message = $"Couldn't save {active.Name}: {error.Message}.";
                _presetPanel.ShowResult(message);
                ShowChainMessage(message);
            }
        });
    }

    private async Task SavePresetAsAsync(string name, PresetStart start, StarterPresets.Starter? starter) => await RunCommandAsync(async engine =>
    {
        try
        {
            if (start == PresetStart.Current)
            {
                await ApplyPendingChainNowAsync(engine);
                ShowPresets(await engine.SavePresetAsync(name, _lifetime.Token));
                ShowActivePreset(new(name, false), _chain.Draft);
                ShowChainMessage($"Saved {name}.");
            }
            else
            {
                // A new document from a chain other than the current one, then loaded: the sound switches to it.
                var chain = start == PresetStart.BuiltIn && starter is not null ? starter.Chain : new ChainConfig(false, []);
                ShowPresets(await engine.ImportPresetAsync(PresetDocuments.Create(name, chain), _lifetime.Token));
                if (await _chain.ReplaceAsync(() => engine.LoadPresetAsync(name, _lifetime.Token)) is not { } state) { return; }
                ShowState(state, false);
                ShowActivePreset(new(name, false), state.Settings.Chain);
                ShowChainMessage(start == PresetStart.BuiltIn ? $"Saved {name} from {starter?.Name} and switched to it." : $"Saved {name} with no effects and switched to it.");
            }
            _presetPanel.ShowResult($"Saved {name}.");
        }
        catch (EngineException error) when (error.Code == "invalid_params")
        {
            var message = $"Couldn't save {name}: {error.Message}.";
            _presetPanel.ShowResult(message);
            ShowChainMessage(message);
        }
    });

    private async Task LoadPresetAsync(string? name) => await RunCommandAsync(async engine =>
    {
        if (name is null) { return; }
        if (await _chain.ReplaceAsync(() => engine.LoadPresetAsync(name, _lifetime.Token)) is not { } state) { return; }
        ShowState(state, false);
        ShowActivePreset(new(name, false), state.Settings.Chain);
        ShowChainMessage($"Loaded {name}. Device, monitor volume and mute settings were preserved.");
    });

    /// <summary>A built-in chain replaces the current one; nothing is written to the preset folder.</summary>
    private async Task LoadStarterAsync(StarterPresets.Starter starter) => await RunCommandAsync(async engine =>
    {
        if (await _chain.ReplaceAsync(() => engine.SetChainAsync(starter.Chain, _lifetime.Token)) is not { } state) { return; }
        ShowState(state, false);
        ShowActivePreset(new(starter.Name, true), state.Settings.Chain);
        if (EffectsEditor.View is ChainView.Split or ChainView.Editor) { EffectsEditor.ShowOverview(); }
        ShowChainMessage($"Loaded the built-in {starter.Name} preset. Save it as your own to keep changes.");
    });

    private async Task RevertPresetAsync()
    {
        _presetFlyout.Hide();
        switch (_activePreset)
        {
            case { Starter: true } starter when StarterPresets.All.FirstOrDefault(s => s.Name == starter.Name) is { } choice:
                await LoadStarterAsync(choice);
                break;
            case { Starter: false } saved:
                await LoadPresetAsync(saved.Name);
                break;
        }
    }

    /// <summary>Imports a preset file; the same JSON as Export and as yap has always written.</summary>
    private async Task ImportPresetFileAsync()
    {
        _presetFlyout.Hide();
        var picker = new Windows.Storage.Pickers.FileOpenPicker { SuggestedStartLocation = Windows.Storage.Pickers.PickerLocationId.DocumentsLibrary };
        picker.FileTypeFilter.Add(".json");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        if (await picker.PickSingleFileAsync() is not { } file) { return; }
        string text;
        try
        {
            using var stream = await file.OpenStreamForReadAsync();
            text = await PresetDocuments.ReadAsync(stream, _lifetime.Token);
        }
        catch (OperationCanceledException) when (_lifetime.IsCancellationRequested) { return; }
        catch (InvalidDataException e) { ShowChainMessage(e.Message); return; }
        catch (System.Text.DecoderFallbackException) { ShowChainMessage("Choose a UTF-8 preset file."); return; }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
        {
            ShowChainMessage($"Couldn't read {file.Name}.");
            return;
        }
        var name = PresetDocuments.Name(text);
        if (name is null) { ShowChainMessage($"{file.Name} isn't a yap preset."); return; }
        if (_presetNames.Contains(name) && !await ConfirmAsync($"Replace {name}?", $"You already have a preset called {name}. The imported one replaces it.", "Replace")) { return; }
        await RunCommandAsync(async engine =>
        {
            try { ShowPresets(await engine.ImportPresetAsync(text, _lifetime.Token)); }
            catch (EngineException error) when (error.Code == "invalid_params") { ShowChainMessage($"{file.Name} can't be imported: {error.Message}."); return; }
            if (_activePreset is { Starter: false } active && active.Name == name) { _presetBaseline = PresetDocuments.Chain(text); UpdatePresetDirty(); }
            ShowChainMessage($"Imported {name}. Open presets to load it.");
        });
    }

    private async Task ExportPresetFileAsync(string name)
    {
        _presetFlyout.Hide();
        string? json = null;
        await RunCommandAsync(async engine => json = (await engine.ExportPresetAsync(name, _lifetime.Token)).Json);
        if (json is null) { return; }
        var picker = new Windows.Storage.Pickers.FileSavePicker { SuggestedStartLocation = Windows.Storage.Pickers.PickerLocationId.DocumentsLibrary, SuggestedFileName = name };
        picker.FileTypeChoices.Add("yap preset", [".json"]);
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        if (await picker.PickSaveFileAsync() is not { } file) { return; }
        try
        {
            // The document exactly as the engine keeps it.
            await Windows.Storage.FileIO.WriteBytesAsync(file, System.Text.Encoding.UTF8.GetBytes(json));
            ShowChainMessage($"Exported {name} to {file.Name}.");
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or System.Runtime.InteropServices.COMException)
        {
            ShowChainMessage($"Couldn't write {file.Name}.");
        }
    }

    private async Task RenamePresetAsync(string from, string to)
    {
        if (_presetNames.Contains(to))
        {
            _presetFlyout.Hide();
            if (!await ConfirmAsync($"Replace {to}?", $"You already have a preset called {to}. Renaming {from} replaces it.", "Replace")) { return; }
        }
        await RunCommandAsync(async engine =>
        {
            try
            {
                var document = (await engine.ExportPresetAsync(from, _lifetime.Token)).Json;
                if (PresetDocuments.WithName(document, to) is not { } renamed) { ShowChainMessage($"Couldn't rename {from}."); return; }
                await engine.ImportPresetAsync(renamed, _lifetime.Token);
                var list = await engine.DeletePresetAsync(from, _lifetime.Token);
                var wasActive = _activePreset is { Starter: false } active && active.Name == from;
                var baseline = _presetBaseline;
                if (wasActive) { _activePreset = new(to, false); }
                ShowPresets(list);
                if (wasActive) { ShowActivePreset(new(to, false), baseline); }
                ShowChainMessage($"Renamed {from} to {to}.");
            }
            catch (EngineException error) when (error.Code == "invalid_params")
            {
                var message = $"Couldn't rename {from}: {error.Message}.";
                _presetPanel.ShowResult(message);
                ShowChainMessage(message);
            }
        });
    }

    private async Task DuplicatePresetAsync(string name) => await RunCommandAsync(async engine =>
    {
        try
        {
            var copy = PresetDiff.CopyName(name, _presetNames.ToHashSet());
            var document = (await engine.ExportPresetAsync(name, _lifetime.Token)).Json;
            if (PresetDocuments.WithName(document, copy) is not { } duplicate) { ShowChainMessage($"Couldn't duplicate {name}."); return; }
            ShowPresets(await engine.ImportPresetAsync(duplicate, _lifetime.Token));
            _presetPanel.ShowResult($"Made {copy}.");
            ShowChainMessage($"Made {copy}, a copy of {name}.");
        }
        catch (EngineException error) when (error.Code == "invalid_params")
        {
            var message = $"Couldn't duplicate {name}: {error.Message}.";
            _presetPanel.ShowResult(message);
            ShowChainMessage(message);
        }
    });

    private async Task DeletePresetAsync(string name) => await RunCommandAsync(async engine =>
    {
        ShowPresets(await engine.DeletePresetAsync(name, _lifetime.Token));
        _presetPanel.ShowResult($"Deleted {name}.");
        ShowChainMessage($"Deleted {name}.");
    });

    private async Task<bool> ConfirmAsync(string title, string text, string action)
    {
        if (Root.XamlRoot is null) { return false; }
        var dialog = new ContentDialog
        {
            Title = title, Content = text, PrimaryButtonText = action, CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close, XamlRoot = Root.XamlRoot, RequestedTheme = Root.ActualTheme,
        };
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }
}
