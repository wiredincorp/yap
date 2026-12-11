using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.System;
using Windows.UI.Core;

namespace MicChain.App;

/// <summary>
/// Settings › Hotkeys: a row per action with the key it has, a button that
/// takes the next key pressed, and a clear button. While a row is taking a
/// key, yap's global hotkeys are off (<see cref="CaptureChanged"/>), so the
/// key reaches this page instead of doing its action.
/// </summary>
internal sealed class HotkeysView : UserControl
{
    private readonly StackPanel _page = new() { Style = TextStyles.Get("SettingsPageStyle"), Margin = new(0) };
    private readonly Func<IReadOnlyDictionary<string, string>?> _bindings;
    private readonly Action<Dictionary<string, string>?> _save;
    private readonly Func<IReadOnlyList<SoundClip>> _sounds;
    private readonly Dictionary<string, Row> _rows = [];
    private IReadOnlyList<HotkeyEntry> _entries = [];
    private string? _capturing;
    private VirtualKey? _swallowKeyUp;

    private sealed record Row(Button Key, Button Clear, TextBlock Message);

    /// <summary>True while a row waits for a key; false when it got one or gave up.</summary>
    public event EventHandler<bool>? CaptureChanged;

    public HotkeysView(Func<IReadOnlyDictionary<string, string>?> bindings, Action<Dictionary<string, string>?> save, Func<IReadOnlyList<SoundClip>> sounds)
    {
        _bindings = bindings;
        _save = save;
        _sounds = sounds;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        Content = _page;
        PreviewKeyDown += OnPreviewKeyDown;
        PreviewKeyUp += (_, e) =>
        {
            // The key that finished a capture would otherwise click the focused button on its way up.
            if (_capturing is not null || e.Key == _swallowKeyUp) { e.Handled = true; _swallowKeyUp = null; }
        };
        Render();
    }

    public bool Capturing => _capturing is not null;

    private string Title(string action) => HotkeyAction.Title(action, id => _sounds().FirstOrDefault(s => s.Id == id)?.Name);

    /// <summary>How each hotkey stands after the last registration.</summary>
    public void ShowStatus(IReadOnlyList<HotkeyEntry> entries)
    {
        _entries = entries;
        foreach (var (action, row) in _rows) { ShowRow(action, row); }
    }

    /// <summary>Lists the actions again, for example after the soundboard changed.</summary>
    public void Render()
    {
        StopCapture();
        _rows.Clear();
        _page.Children.Clear();
        _page.Children.Add(Section("Hotkeys"));
        _page.Children.Add(Group(HotkeyAction.Fixed.Select(action => (action, action switch
        {
            HotkeyAction.Mute => "Mutes or unmutes what others hear, like the footer's mute button.",
            HotkeyAction.PushToTalk => $"Hold to talk: unmutes while the key is down and mutes again {HotkeyIntent.PushToTalkTail.TotalMilliseconds:0} ms after you let go.",
            HotkeyAction.Monitor => "Turns hearing yourself on or off.",
            _ => "Stops every soundboard sound that is playing.",
        }))));
        _page.Children.Add(Note("They work in every app, games and full-screen apps included, while yap's window is open (minimized is fine; closed to the notification area is not). A key set here goes to yap instead of the app in front, so pick one you don't use elsewhere. None is set until you set it."));
        _page.Children.Add(Section("Soundboard"));
        var sounds = _sounds();
        if (sounds.Count == 0)
        {
            _page.Children.Add(Note("Add sounds to the soundboard (Ctrl+2) to give each one a hotkey."));
        }
        else
        {
            _page.Children.Add(Group(sounds.Select(s => (HotkeyAction.Pad(s.Id), SoundboardView.Time(s.LengthMs)))));
        }
    }

    /// <summary>Starts taking a key for <paramref name="action"/>, as if its button was clicked.</summary>
    public void Capture(string action)
    {
        if (!_rows.TryGetValue(action, out var row)) { return; }
        row.Key.StartBringIntoView();
        row.Key.Focus(FocusState.Programmatic);
        StartCapture(action);
    }

    private static TextBlock Section(string text) => new() { Text = text, Style = TextStyles.Get("SettingsSectionStyle") };

    private static TextBlock Note(string text) => new() { Text = text, Style = TextStyles.Get("SettingsNoteStyle") };

    private Border Group(IEnumerable<(string Action, string Description)> actions)
    {
        var list = new StackPanel();
        foreach (var (action, description) in actions)
        {
            if (list.Children.Count > 0) { list.Children.Add(new Border { Style = TextStyles.Get("SettingsDividerStyle") }); }
            list.Children.Add(BuildRow(action, description));
        }
        return new Border { Style = TextStyles.Get("SettingsGroupStyle"), Child = list };
    }

    private StackPanel BuildRow(string action, string description)
    {
        var key = new Button { MinWidth = 150, HorizontalContentAlignment = HorizontalAlignment.Center };
        key.Click += (_, _) => { if (_capturing == action) { StopCapture(); } else { StartCapture(action); } };
        key.LostFocus += (_, _) => { if (_capturing == action) { StopCapture(); } };
        var clear = new Button { Content = new FontIcon { Glyph = "", FontSize = 12 }, Padding = new(8), VerticalAlignment = VerticalAlignment.Stretch };
        AutomationProperties.SetName(clear, $"Clear the hotkey for {Title(action)}");
        ToolTipService.SetToolTip(clear, "Clear");
        clear.Click += (_, _) =>
        {
            _save(HotkeyPlan.With(_bindings(), action, null));
            key.Focus(FocusState.Programmatic);
        };
        var controls = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { key, clear } };
        var message = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
        message.Margin = new(16, 0, 16, 12);
        message.Visibility = Visibility.Collapsed;
        var row = new Row(key, clear, message);
        _rows[action] = row;
        ShowRow(action, row);
        return new StackPanel { Children = { new SettingRow { Title = Title(action), Description = description, Children = { controls } }, message } };
    }

    private void ShowRow(string action, Row row, string? problem = null)
    {
        var text = _bindings() is { } b && b.TryGetValue(action, out var t) ? t : null;
        var shown = text is not null && Hotkey.TryParse(text, out var parsed) ? parsed.ToString() : text;
        var capturing = _capturing == action;
        row.Key.Content = capturing ? "Press a key…" : shown ?? "Not set";
        AutomationProperties.SetName(row.Key, capturing ? $"Press the key for {Title(action)}, or Esc to cancel"
            : $"Hotkey for {Title(action)}: {shown ?? "not set"}");
        ToolTipService.SetToolTip(row.Key, capturing ? "Press the key, with Ctrl, Alt, Shift or Win if you like. Esc cancels." : "Click, then press a key");
        row.Clear.Visibility = shown is null || capturing ? Visibility.Collapsed : Visibility.Visible;
        var message = problem ?? (capturing ? null : _entries.FirstOrDefault(e => e.Action == action)?.Message);
        row.Message.Text = message ?? string.Empty;
        row.Message.Visibility = message is null ? Visibility.Collapsed : Visibility.Visible;
    }

    private void StartCapture(string action)
    {
        var previous = _capturing;
        _capturing = action;
        if (previous is not null && _rows.TryGetValue(previous, out var old)) { ShowRow(previous, old); }
        if (_rows.TryGetValue(action, out var row)) { ShowRow(action, row); }
        if (previous is null) { CaptureChanged?.Invoke(this, true); }
    }

    private void StopCapture(string? problem = null)
    {
        if (_capturing is not { } action) { return; }
        _capturing = null;
        if (_rows.TryGetValue(action, out var row)) { ShowRow(action, row, problem); }
        CaptureChanged?.Invoke(this, false);
    }

    private static bool Down(VirtualKey key) =>
        InputKeyboardSource.GetKeyStateForCurrentThread(key).HasFlag(CoreVirtualKeyStates.Down);

    private void OnPreviewKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (_capturing is not { } action) { return; }
        var modifiers = HotkeyModifiers.None;
        if (Down(VirtualKey.Control)) { modifiers |= HotkeyModifiers.Ctrl; }
        if (Down(VirtualKey.Menu)) { modifiers |= HotkeyModifiers.Alt; }
        if (Down(VirtualKey.Shift)) { modifiers |= HotkeyModifiers.Shift; }
        if (Down(VirtualKey.LeftWindows) || Down(VirtualKey.RightWindows)) { modifiers |= HotkeyModifiers.Win; }
        var key = (int)e.Key;
        // Tab on its own moves on, as everywhere else; leaving the button gives up.
        if (e.Key == VirtualKey.Tab && modifiers == HotkeyModifiers.None) { return; }
        e.Handled = true;
        if (e.Key == VirtualKey.Escape && modifiers == HotkeyModifiers.None) { StopCapture(); return; }
        if (Hotkey.IsModifierKey(key)) { return; }
        var hotkey = new Hotkey(modifiers, key);
        _swallowKeyUp = e.Key;
        if (HotkeyPlan.CheckNew(action, hotkey, _bindings(), Title) is { } problem)
        {
            if (_rows.TryGetValue(action, out var row)) { ShowRow(action, row, problem); }
            return;
        }
        // Saving lists the new key; registering it reports whether another app has it.
        _capturing = null;
        CaptureChanged?.Invoke(this, false);
        _save(HotkeyPlan.With(_bindings(), action, hotkey));
    }
}
