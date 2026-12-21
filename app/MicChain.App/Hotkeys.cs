namespace MicChain.App;

/// <summary>The modifier keys of a hotkey; the values are RegisterHotKey's MOD_ flags.</summary>
[Flags]
public enum HotkeyModifiers
{
    None = 0,
    Alt = 0x1,
    Ctrl = 0x2,
    Shift = 0x4,
    Win = 0x8,
}

/// <summary>
/// A global hotkey: modifiers and one Windows virtual key. Written as its
/// display text, such as "Ctrl+Alt+M" or "Num 5", which is also how ui.json
/// stores it.
/// </summary>
public readonly record struct Hotkey(HotkeyModifiers Modifiers, int Key)
{
    public const int F12 = 0x7B;

    /// <summary>Keys yap names, by virtual key; anything else cannot be a hotkey.</summary>
    private static readonly Dictionary<int, string> Names = BuildNames();
    private static readonly Dictionary<string, int> ByName = Names.ToDictionary(p => p.Value, p => p.Key, StringComparer.OrdinalIgnoreCase);

    private static Dictionary<int, string> BuildNames()
    {
        var names = new Dictionary<int, string>();
        for (var c = 'A'; c <= 'Z'; c++) { names[c] = c.ToString(); }
        for (var d = 0; d <= 9; d++) { names['0' + d] = d.ToString(); names[0x60 + d] = $"Num {d}"; }
        for (var f = 1; f <= 24; f++) { names[0x70 + f - 1] = $"F{f}"; }
        names[0x6A] = "Num Multiply"; names[0x6B] = "Num Add"; names[0x6D] = "Num Subtract";
        names[0x6E] = "Num Decimal"; names[0x6F] = "Num Divide";
        names[0x08] = "Backspace"; names[0x09] = "Tab"; names[0x0D] = "Enter"; names[0x13] = "Pause";
        names[0x14] = "Caps Lock"; names[0x1B] = "Esc"; names[0x20] = "Space";
        names[0x21] = "Page Up"; names[0x22] = "Page Down"; names[0x23] = "End"; names[0x24] = "Home";
        names[0x25] = "Left"; names[0x26] = "Up"; names[0x27] = "Right"; names[0x28] = "Down";
        names[0x2D] = "Insert"; names[0x2E] = "Delete"; names[0x91] = "Scroll Lock";
        names[0xBA] = ";"; names[0xBB] = "="; names[0xBC] = ","; names[0xBD] = "-"; names[0xBE] = ".";
        names[0xBF] = "/"; names[0xC0] = "`"; names[0xDB] = "["; names[0xDC] = "\\"; names[0xDD] = "]"; names[0xDE] = "'";
        return names;
    }

    /// <summary>Whether yap can name (and so store) this key.</summary>
    public static bool Known(int key) => Names.ContainsKey(key);

    /// <summary>The Shift, Ctrl, Alt and Win keys themselves (either side): they only modify another key.</summary>
    public static bool IsModifierKey(int key) => key is 0x10 or 0x11 or 0x12 or 0x5B or 0x5C or >= 0xA0 and <= 0xA5;

    /// <summary>
    /// Keys that type nothing and that most apps leave alone, so taking them in
    /// every app costs little: F1 to F11 and F13 to F24, Pause, Scroll Lock and
    /// the number pad. Every other key needs Ctrl, Alt or Win.
    /// </summary>
    public static bool UsableAlone(int key) => key is >= 0x70 and <= 0x7A or >= 0x7C and <= 0x87 or 0x13 or 0x91 or >= 0x60 and <= 0x6F and not 0x6C;

    public override string ToString()
    {
        var parts = new List<string>(5);
        if (Modifiers.HasFlag(HotkeyModifiers.Ctrl)) { parts.Add("Ctrl"); }
        if (Modifiers.HasFlag(HotkeyModifiers.Alt)) { parts.Add("Alt"); }
        if (Modifiers.HasFlag(HotkeyModifiers.Shift)) { parts.Add("Shift"); }
        if (Modifiers.HasFlag(HotkeyModifiers.Win)) { parts.Add("Win"); }
        parts.Add(Names.TryGetValue(Key, out var name) ? name : $"Key {Key}");
        return string.Join('+', parts);
    }

    /// <summary>Reads "Ctrl+Alt+M" and the like, in any case; false for anything yap cannot register.</summary>
    public static bool TryParse(string? text, out Hotkey hotkey)
    {
        hotkey = default;
        if (string.IsNullOrWhiteSpace(text)) { return false; }
        var parts = text.Split('+', StringSplitOptions.TrimEntries);
        // "Ctrl+Num Add" splits cleanly; a trailing "+" would leave an empty key.
        if (parts.Length == 0 || parts[^1].Length == 0) { return false; }
        var modifiers = HotkeyModifiers.None;
        foreach (var part in parts[..^1])
        {
            var flag = part.ToLowerInvariant() switch
            {
                "ctrl" or "control" => HotkeyModifiers.Ctrl,
                "alt" => HotkeyModifiers.Alt,
                "shift" => HotkeyModifiers.Shift,
                "win" or "windows" => HotkeyModifiers.Win,
                _ => HotkeyModifiers.None,
            };
            if (flag == HotkeyModifiers.None || modifiers.HasFlag(flag)) { return false; }
            modifiers |= flag;
        }
        if (!ByName.TryGetValue(parts[^1], out var key)) { return false; }
        hotkey = new Hotkey(modifiers, key);
        return true;
    }

    /// <summary>
    /// Why this key cannot be a global hotkey, or null when it can. A typing key
    /// on its own (or with only Shift) would stop that key typing in every app.
    /// </summary>
    public string? Problem()
    {
        if (!Known(Key) || IsModifierKey(Key)) { return "yap can't use that key. Try a letter, a number or a function key with Ctrl or Alt."; }
        // Windows keeps F12 for debuggers, whatever the modifiers.
        if (Key == F12) { return "Windows keeps F12 for debuggers. Pick another key."; }
        var strong = Modifiers & (HotkeyModifiers.Ctrl | HotkeyModifiers.Alt | HotkeyModifiers.Win);
        if (strong == HotkeyModifiers.None && !UsableAlone(Key))
        {
            return $"Add Ctrl, Alt or Win: on its own, {this} would stop working for typing in every app.";
        }
        return null;
    }

    /// <summary>
    /// yap's own window shortcuts. A global hotkey takes its key from every app,
    /// yap included, so these would stop working in yap.
    /// </summary>
    public string? InAppUse()
    {
        if (Modifiers == (HotkeyModifiers.Ctrl | HotkeyModifiers.Shift) && Key == 'S')
        {
            return "Ctrl+Shift+S saves as a new preset";
        }
        if (Modifiers != HotkeyModifiers.Ctrl) { return null; }
        return Key switch
        {
            'K' => "Ctrl+K opens yap's command palette",
            'S' => "Ctrl+S saves the active preset",
            0xBC => "Ctrl+, opens yap's settings",
            >= '1' and <= '5' => $"Ctrl+{(char)Key} switches yap's pages",
            _ => null,
        };
    }
}

/// <summary>What a hotkey can do. Soundboard pads are "pad:" and the sound's id.</summary>
public static class HotkeyAction
{
    public const string Mute = "mute";
    public const string PushToTalk = "pushToTalk";
    public const string Monitor = "monitor";
    public const string StopSounds = "stopSounds";
    public const string PadPrefix = "pad:";

    /// <summary>The actions that are always there, in the order Settings lists them.</summary>
    public static readonly IReadOnlyList<string> Fixed = (string[])[Mute, PushToTalk, Monitor, StopSounds];

    public static string Pad(string soundId) => PadPrefix + soundId;

    public static string? PadId(string action) => action.StartsWith(PadPrefix, StringComparison.Ordinal) ? action[PadPrefix.Length..] : null;

    public static string Title(string action, Func<string, string?>? soundName = null) => action switch
    {
        Mute => "Mute or unmute",
        PushToTalk => "Push to talk",
        Monitor => "Monitor on or off",
        StopSounds => "Stop all sounds",
        _ when PadId(action) is { } id => $"Play {soundName?.Invoke(id) ?? "a sound"}",
        _ => action,
    };
}

/// <summary>How one hotkey stands after yap tried to register it.</summary>
public enum HotkeyStatus
{
    /// <summary>Registered: it works in every app.</summary>
    Ready,
    /// <summary>The text in ui.json is not a key yap knows.</summary>
    Unreadable,
    /// <summary>Not allowed (see <see cref="Hotkey.Problem"/>).</summary>
    NotAllowed,
    /// <summary>Another of yap's actions has the same key; the first in the list keeps it.</summary>
    Duplicate,
    /// <summary>Another app (or Windows) already registered it.</summary>
    Taken,
    /// <summary>Windows refused it for another reason.</summary>
    Failed,
}

/// <summary>One action's hotkey and how it stands.</summary>
public sealed record HotkeyEntry(string Action, string Text, Hotkey? Key, HotkeyStatus Status, string? Detail = null)
{
    /// <summary>What Settings says under the row; null when it works.</summary>
    public string? Message => Status switch
    {
        HotkeyStatus.Ready => null,
        HotkeyStatus.Unreadable => $"yap can't read \"{Text}\". Set it again.",
        HotkeyStatus.NotAllowed => Detail,
        HotkeyStatus.Duplicate => $"{Text} is already set for {Detail}. Pick another key.",
        HotkeyStatus.Taken => $"Another app already uses {Text}. Pick another key, or change it in that app.",
        _ => $"Windows didn't accept {Text}{(Detail is null ? "" : $" ({Detail})")}. Pick another key.",
    };
}

/// <summary>Which saved hotkeys yap registers, and why any are left out.</summary>
public static class HotkeyPlan
{
    /// <summary>Windows' answer when another program registered the key first (ERROR_HOTKEY_ALREADY_REGISTERED).</summary>
    public const int AlreadyRegistered = 1409;

    /// <summary>
    /// The actions to offer and the hotkeys to register: the fixed actions, then
    /// a pad per sound. Bindings for sounds that are gone are left out. Every
    /// entry is <see cref="HotkeyStatus.Ready"/> until Windows answers (<see cref="WithResults"/>).
    /// </summary>
    public static IReadOnlyList<HotkeyEntry> Build(IReadOnlyDictionary<string, string>? bindings, IEnumerable<string> soundIds,
        Func<string, string>? title = null)
    {
        title ??= action => HotkeyAction.Title(action);
        var entries = new List<HotkeyEntry>();
        var taken = new Dictionary<Hotkey, string>();
        foreach (var action in HotkeyAction.Fixed.Concat(soundIds.Select(HotkeyAction.Pad)))
        {
            if (bindings is null || !bindings.TryGetValue(action, out var text) || string.IsNullOrWhiteSpace(text)) { continue; }
            if (!Hotkey.TryParse(text, out var key)) { entries.Add(new(action, text, null, HotkeyStatus.Unreadable)); continue; }
            var shown = key.ToString();
            if (key.Problem() is { } problem) { entries.Add(new(action, shown, key, HotkeyStatus.NotAllowed, problem)); continue; }
            if (taken.TryGetValue(key, out var first)) { entries.Add(new(action, shown, key, HotkeyStatus.Duplicate, title(first))); continue; }
            taken[key] = action;
            entries.Add(new(action, shown, key, HotkeyStatus.Ready));
        }
        return entries;
    }

    /// <summary>The entries to hand to Windows.</summary>
    public static IEnumerable<HotkeyEntry> ToRegister(IReadOnlyList<HotkeyEntry> entries) => entries.Where(e => e.Status == HotkeyStatus.Ready);

    /// <summary>
    /// Folds in Windows' answer for each registered action: 0 for success, or the
    /// Win32 error code. <see cref="AlreadyRegistered"/> means another app has the key.
    /// </summary>
    public static IReadOnlyList<HotkeyEntry> WithResults(IReadOnlyList<HotkeyEntry> entries, IReadOnlyDictionary<string, int> errors) =>
        entries.Select(e => e.Status != HotkeyStatus.Ready || !errors.TryGetValue(e.Action, out var error) || error == 0 ? e
            : error == AlreadyRegistered ? e with { Status = HotkeyStatus.Taken }
            : e with { Status = HotkeyStatus.Failed, Detail = $"error {error}" }).ToList();

    /// <summary>
    /// Checks a key the user just pressed for <paramref name="action"/>: null when
    /// it can be saved, else why not. Another action with the same key, or one of
    /// yap's window shortcuts, is a conflict.
    /// </summary>
    public static string? CheckNew(string action, Hotkey key, IReadOnlyDictionary<string, string>? bindings, Func<string, string>? title = null)
    {
        title ??= a => HotkeyAction.Title(a);
        if (key.Problem() is { } problem) { return problem; }
        if (key.InAppUse() is { } use) { return $"{use}. Pick another key."; }
        if (bindings is not null)
        {
            foreach (var (other, text) in bindings)
            {
                if (other != action && Hotkey.TryParse(text, out var existing) && existing == key)
                {
                    return $"{key} is already set for {title(other)}. Clear it there first, or pick another key.";
                }
            }
        }
        return null;
    }

    /// <summary>The bindings with <paramref name="action"/> set to <paramref name="key"/>, or removed when null.</summary>
    public static Dictionary<string, string>? With(IReadOnlyDictionary<string, string>? bindings, string action, Hotkey? key)
    {
        var next = bindings is null ? new Dictionary<string, string>() : new Dictionary<string, string>(bindings);
        if (key is { } k) { next[action] = k.ToString(); } else { next.Remove(action); }
        return next.Count == 0 ? null : next;
    }
}

/// <summary>
/// What the hotkeys want the mute and monitor switches to be. A key press may
/// come while another engine request is running; the wish waits here and is
/// sent once that request is done, so a push-to-talk release is never lost.
/// </summary>
public sealed class HotkeyIntent
{
    /// <summary>After push-to-talk is let go, the mic stays open this long, so the end of a word is not cut.</summary>
    public static readonly TimeSpan PushToTalkTail = TimeSpan.FromMilliseconds(200);

    public bool? Mute { get; private set; }
    public bool? Monitor { get; private set; }
    public bool Talking { get; private set; }

    /// <summary>The mute hotkey: the opposite of what the mute will be once pending wishes are sent.</summary>
    public void ToggleMute(bool currentlyMuted) => Mute = !(Mute ?? currentlyMuted);

    public void ToggleMonitor(bool currentlyOn) => Monitor = !(Monitor ?? currentlyOn);

    /// <summary>Push-to-talk held: unmute.</summary>
    public void Talk() { Talking = true; Mute = false; }

    /// <summary>Push-to-talk let go (after <see cref="PushToTalkTail"/>): mute again.</summary>
    public void StopTalking()
    {
        if (!Talking) { return; }
        Talking = false;
        Mute = true;
    }

    /// <summary>The mute to send now, or null when nothing has to change. Taking it clears the wish.</summary>
    public bool? TakeMute(bool currentlyMuted)
    {
        var wanted = Mute;
        Mute = null;
        return wanted is { } w && w != currentlyMuted ? w : null;
    }

    public bool? TakeMonitor(bool currentlyOn)
    {
        var wanted = Monitor;
        Monitor = null;
        return wanted is { } w && w != currentlyOn ? w : null;
    }
}
