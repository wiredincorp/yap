using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

internal sealed partial class ChannelsView
{
    private WindowsAudioSessions? _windows;
    private WindowsSession[] _snapshot = [];
    private string? _sessionError;

    private void UpdatePolling()
    {
        if (!_active || !IsLoaded || _editing is not null) { StopPolling(); return; }
        _appSources.Active = true;
        _ = RefreshAsync();
        _poll.Start();
        _meters.Start();
        if (_windows is not null) { return; }
        var queue = DispatcherQueue;
        WindowsAudioSessions? worker = null;
        worker = new WindowsAudioSessions((sessions, revision, error) => queue.TryEnqueue(() =>
        {
            // Ignore callbacks from a previous page visit and reads overtaken by a local edit.
            if (worker is null || worker != _windows || revision != worker.Revision) { return; }
            if (error is not null && error != _sessionError) { _host.ShowMessage(error); }
            _sessionError = error;
            _snapshot = sessions;
            SyncSessions();
        }));
        _windows = worker;
    }

    private void StopPolling()
    {
        _appSources.Active = false;
        _poll.Stop();
        _meters.Stop();
        _windows?.Dispose();
        _windows = null;
    }

    // Reconcile by stable session group. Starting a game must not rebuild a fader being dragged.
    private void SyncSessions()
    {
        var visible = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var changed = false;
        string? follow = null;
        foreach (var session in _snapshot)
        {
            var app = ChannelStrips.SessionApp(session.Exe, _apps);
            if (ChannelStrips.AssignedGroup(app) is { } group && _byId.ContainsKey(group))
            {
                if (_selected == session.Id) { follow = group; }
                continue;
            }
            visible.Add(session.Id);
            var name = app?.Name ?? session.Name;
            var device = _devices.Devices.FirstOrDefault(d => string.Equals(d.Id, session.Device, StringComparison.OrdinalIgnoreCase))?.Name
                ?? session.DeviceName;
            var iconPath = session.IsSystemSounds ? null : session.Path ?? app?.Path;
            if (!_byId.TryGetValue(session.Id, out var strip))
            {
                strip = BuildSessionStrip(session, name, iconPath);
                AddStrip(strip);
                changed = true;
            }
            else if (!session.IsSystemSounds)
            {
                AppIcons.Show(strip.Icon, iconPath, 28);
            }

            var previous = strip.Session;
            strip.Session = session;
            strip.Volume!.Show(session.Volume);
            strip.Volume.Peak(session.Peak);
            if (previous?.Muted != session.Muted || strip.Name.Text != name)
            {
                strip.Mute.IsChecked = session.Muted;
                var tip = $"{(session.Muted ? "Unmute" : "Mute")} {name} in Windows";
                ToolTipService.SetToolTip(strip.Mute, tip);
                AutomationProperties.SetName(strip.Mute, tip);
            }
            if (previous is null || strip.Name.Text != name)
            {
                SetText(strip.Name, name);
                strip.Volume.Rename(name);
                AutomationProperties.SetName(strip.Header, $"{name}: Windows playback");
                AutomationProperties.SetName(strip.More, $"{name} playback details");
            }
            var line = ChannelStrips.WindowsSessionSub(session.Muted, session.Active, device);
            var status = ChannelStrips.WindowsSessionStatus(session.Muted, session.Active, device);
            if (previous is null || strip.Sub.Text != line || previous.Active != session.Active || previous.Muted != session.Muted || previous.DeviceName != device)
            {
                SetText(strip.Sub, line);
                ToolTipService.SetToolTip(strip.Sub, status);
                ToolTipService.SetToolTip(strip.Header, $"{name} · {device ?? "Windows playback"}");
                if (strip.Id == _selected) { UpdateInspectorHeader(); }
            }
        }
        foreach (var strip in _byId.Values.Where(s => s.Session is not null && !visible.Contains(s.Id)).ToArray())
        {
            _strips.Children.Remove(strip.Root);
            _byId.Remove(strip.Id);
            changed = true;
        }
        if (changed) { FitStrips(); }
        if (!_byId.ContainsKey(_selected)) { Select(follow ?? ChannelStrips.MicId, tab: 0); }
    }

    private Strip BuildSessionStrip(WindowsSession session, string name, string? iconPath)
    {
        var id = session.Id;
        var (header, icon, tag, title, sub) = StripHeader(id, session.IsSystemSounds ? "SYS" : "WIN", name);
        if (session.IsSystemSounds && icon.Children.Count > 0 && icon.Children[0] is Border badge)
        {
            badge.Child = new FontIcon
            {
                Glyph = "\uE767",
                FontSize = 15,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
            };
        }
        else
        {
            AppIcons.Show(icon, iconPath, 28);
        }

        var volume = new MixerFader(_theme, id, false, level =>
        {
            _windows?.SetVolume(id, level);
            return Task.CompletedTask;
        }, windows: true);
        var mute = new ToggleButton { Content = "M", Style = MixerTheme.Style(_theme, "StripToggleStyle") };
        ApplyStripMuteStyle(mute);
        AutomationProperties.SetAutomationId(mute, "Mute-" + id);
        mute.Click += (_, _) => _windows?.SetMute(id, mute.IsChecked == true);
        var details = new Button { Content = "···", Style = MixerTheme.Style(_theme, "StripButtonStyle") };
        details.Click += (_, _) => Select(id);
        ToolTipService.SetToolTip(details, "Playback details");
        return new Strip
        {
            Id = id, Header = header, Icon = icon, Tag = tag, Name = title, Sub = sub,
            Volume = volume, Mute = mute, More = details, Root = StripRoot(header, volume.Root, Buttons(mute, details)),
        };
    }

    private void BuildSessionInspector(Strip strip)
    {
        _howTip.Title = "How the mixer works";
        _howTip.Subtitle = HowItWorks;
        var session = strip.Session!;
        var text = "VOL and mute control this Windows session directly. Its sound stays out of your mic and monitor.";
        Add(Section("PLAYBACK", TextStyles.Text(text, TextStyles.Body, wrap: true)));
        if (session.IsSystemSounds || session.Exe is not { } exe) { return; }

        Add(TextStyles.Text($"{exe} · PID {session.ProcessId}", TextStyles.SecondaryCaption, wrap: true));

        if (ChannelStrips.IsCallApp(exe))
        {
            var warnGrid = new Grid { ColumnSpacing = 8 };
            warnGrid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            warnGrid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            var warnIcon = new TextBlock
            {
                Text = "\uE7BA",
                FontFamily = new FontFamily("Segoe Fluent Icons"),
                FontSize = 14,
                Style = MixerTheme.Style(_theme, "WarmTextStyle"),
                VerticalAlignment = VerticalAlignment.Top,
                Margin = new(0, 2, 0, 0),
            };
            var warnText = new TextBlock
            {
                Text = "Call app. Sharing it can echo voices back to callers.",
                TextWrapping = TextWrapping.Wrap,
                Style = MixerTheme.Style(_theme, "WarmTextStyle"),
            };
            warnGrid.Children.Add(warnIcon);
            warnGrid.Children.Add(warnText); Grid.SetColumn(warnText, 1);
            var warnCard = TextStyles.Card(warnGrid);
            warnCard.CornerRadius = new(8);
            warnCard.Padding = new(10, 8, 10, 8);
            Add(warnCard);
        }

        var share = new Button
        {
            Content = "Share in mic…",
            HorizontalAlignment = HorizontalAlignment.Stretch,
            MinHeight = 34,
            CornerRadius = new(8),
            BorderThickness = new(0),
        };
        void UpdateShare() => share.Visibility = _byId.ContainsKey("apps") && ChannelStrips.SessionApp(exe, _apps) is { Enabled: false }
            ? Visibility.Visible : Visibility.Collapsed;
        UpdateShare();
        _inspectorUpdates.Add(UpdateShare);
        share.Click += (_, _) =>
        {
            if (XamlRoot is { } root) { _appSources.OpenPicker(root, "apps", exe); }
        };
        Add(share);
    }
}
