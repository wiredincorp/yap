using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class HotkeyTests
{
    private static Hotkey Key(string text) => Hotkey.TryParse(text, out var key) ? key : throw new ArgumentException(text);

    [Theory]
    [InlineData("Ctrl+Alt+M", HotkeyModifiers.Ctrl | HotkeyModifiers.Alt, 'M')]
    [InlineData("shift+win+F13", HotkeyModifiers.Shift | HotkeyModifiers.Win, 0x7C)]
    [InlineData("Num 5", HotkeyModifiers.None, 0x65)]
    [InlineData("Ctrl+Num Add", HotkeyModifiers.Ctrl, 0x6B)]
    [InlineData("Control + Alt + `", HotkeyModifiers.Ctrl | HotkeyModifiers.Alt, 0xC0)]
    [InlineData("Alt+Page Down", HotkeyModifiers.Alt, 0x22)]
    public void Reads_what_it_writes(string text, HotkeyModifiers modifiers, int key)
    {
        Assert.True(Hotkey.TryParse(text, out var hotkey));
        Assert.Equal(new Hotkey(modifiers, key), hotkey);
        Assert.True(Hotkey.TryParse(hotkey.ToString(), out var again));
        Assert.Equal(hotkey, again);
    }

    [Fact]
    public void Writes_modifiers_in_the_usual_order()
    {
        Assert.Equal("Ctrl+Alt+Shift+Win+P", new Hotkey(HotkeyModifiers.Win | HotkeyModifiers.Shift | HotkeyModifiers.Alt | HotkeyModifiers.Ctrl, 'P').ToString());
        Assert.Equal("Pause", new Hotkey(HotkeyModifiers.None, 0x13).ToString());
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("Ctrl+")]
    [InlineData("Ctrl+Ctrl+M")]
    [InlineData("Hyper+M")]
    [InlineData("Ctrl+NoSuchKey")]
    public void Refuses_text_it_cannot_register(string? text) => Assert.False(Hotkey.TryParse(text, out _));

    [Theory]
    [InlineData("M")]
    [InlineData("Shift+M")]
    [InlineData("Space")]
    [InlineData("Shift+1")]
    [InlineData("Esc")]
    [InlineData("Delete")]
    public void A_typing_key_needs_ctrl_alt_or_win(string text) => Assert.Contains("Add Ctrl, Alt or Win", Key(text).Problem());

    [Theory]
    [InlineData("F1")]
    [InlineData("F13")]
    [InlineData("Shift+F9")]
    [InlineData("Num 0")]
    [InlineData("Num Divide")]
    [InlineData("Pause")]
    [InlineData("Scroll Lock")]
    [InlineData("Ctrl+M")]
    [InlineData("Alt+Space")]
    [InlineData("Win+Shift+M")]
    public void Keys_that_type_nothing_or_have_a_modifier_are_allowed(string text) => Assert.Null(Key(text).Problem());

    [Fact]
    public void F12_is_kept_for_debuggers_and_modifier_keys_alone_are_refused()
    {
        Assert.Contains("F12", Key("Ctrl+F12").Problem());
        Assert.NotNull(new Hotkey(HotkeyModifiers.Ctrl, 0x11).Problem());
        Assert.NotNull(new Hotkey(HotkeyModifiers.Ctrl, 0xFF).Problem());
    }

    [Theory]
    [InlineData("Ctrl+K")]
    [InlineData("Ctrl+S")]
    [InlineData("Ctrl+Shift+S")]
    [InlineData("Ctrl+,")]
    [InlineData("Ctrl+3")]
    public void Yaps_own_window_shortcuts_are_a_conflict(string text)
    {
        Assert.NotNull(Key(text).InAppUse());
        Assert.Contains("Pick another key", HotkeyPlan.CheckNew(HotkeyAction.Mute, Key(text), null));
        Assert.Null(Key("Ctrl+Shift+K").InAppUse());
    }

    [Fact]
    public void Nothing_is_set_by_default()
    {
        Assert.Null(new UiPreferences().Hotkeys);
        Assert.Empty(HotkeyPlan.Build(null, ["a"]));
    }

    [Fact]
    public void A_ui_file_from_before_hotkeys_loads_with_none()
    {
        var path = Path.Combine(Path.GetTempPath(), $"yap-hotkeys-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{"Theme":"Light","AutoUpdate":false}""");
            var loaded = UiPreferences.Load(path, acrylicSupported: true);
            Assert.Null(loaded.Hotkeys);
            Assert.Equal("Light", loaded.Theme);

            (loaded with { Hotkeys = new() { [HotkeyAction.PushToTalk] = "Ctrl+Alt+T", ["pad:x"] = " " } }).Save(path);
            var again = UiPreferences.Load(path, acrylicSupported: true);
            Assert.Equal(new Dictionary<string, string> { [HotkeyAction.PushToTalk] = "Ctrl+Alt+T" }, again.Hotkeys);
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public void The_plan_lists_fixed_actions_then_pads_and_skips_sounds_that_are_gone()
    {
        var bindings = new Dictionary<string, string>
        {
            [HotkeyAction.Pad("b")] = "Num 2",
            [HotkeyAction.Pad("gone")] = "Num 9",
            [HotkeyAction.Mute] = "ctrl+alt+m",
            [HotkeyAction.Monitor] = "Ctrl+Alt+H",
        };
        var plan = HotkeyPlan.Build(bindings, ["a", "b"]);
        Assert.Equal([HotkeyAction.Mute, HotkeyAction.Monitor, "pad:b"], plan.Select(e => e.Action));
        Assert.All(plan, e => Assert.Equal(HotkeyStatus.Ready, e.Status));
        Assert.Equal("Ctrl+Alt+M", plan[0].Text);
        Assert.Equal(3, HotkeyPlan.ToRegister(plan).Count());
    }

    [Fact]
    public void A_key_set_twice_keeps_its_first_action_and_says_so_on_the_second()
    {
        var bindings = new Dictionary<string, string>
        {
            [HotkeyAction.Mute] = "Ctrl+Alt+M",
            [HotkeyAction.Pad("a")] = "Ctrl+Alt+M",
        };
        var plan = HotkeyPlan.Build(bindings, ["a"], action => HotkeyAction.Title(action, _ => "Airhorn"));
        Assert.Equal(HotkeyStatus.Ready, plan[0].Status);
        Assert.Equal(HotkeyStatus.Duplicate, plan[1].Status);
        Assert.Equal("Ctrl+Alt+M is already set for Mute or unmute. Pick another key.", plan[1].Message);
        Assert.Single(HotkeyPlan.ToRegister(plan));
    }

    [Fact]
    public void Unreadable_or_disallowed_keys_are_reported_not_registered()
    {
        var bindings = new Dictionary<string, string> { [HotkeyAction.Mute] = "Ctrl+Banana", [HotkeyAction.Monitor] = "M" };
        var plan = HotkeyPlan.Build(bindings, []);
        Assert.Equal(HotkeyStatus.Unreadable, plan[0].Status);
        Assert.Contains("Ctrl+Banana", plan[0].Message);
        Assert.Equal(HotkeyStatus.NotAllowed, plan[1].Status);
        Assert.Contains("Add Ctrl, Alt or Win", plan[1].Message);
        Assert.Empty(HotkeyPlan.ToRegister(plan));
    }

    [Fact]
    public void A_key_another_app_took_is_reported_as_taken()
    {
        var bindings = new Dictionary<string, string>
        {
            [HotkeyAction.Mute] = "Ctrl+Alt+M",
            [HotkeyAction.Monitor] = "Ctrl+Alt+H",
            [HotkeyAction.StopSounds] = "Ctrl+Alt+S",
        };
        var plan = HotkeyPlan.WithResults(HotkeyPlan.Build(bindings, []), new Dictionary<string, int>
        {
            [HotkeyAction.Mute] = 0,
            [HotkeyAction.Monitor] = HotkeyPlan.AlreadyRegistered,
            [HotkeyAction.StopSounds] = 5,
        });
        Assert.Equal(HotkeyStatus.Ready, plan[0].Status);
        Assert.Null(plan[0].Message);
        Assert.Equal(HotkeyStatus.Taken, plan[1].Status);
        Assert.Equal("Another app already uses Ctrl+Alt+H. Pick another key, or change it in that app.", plan[1].Message);
        Assert.Equal(HotkeyStatus.Failed, plan[2].Status);
        Assert.Contains("error 5", plan[2].Message);
    }

    [Fact]
    public void A_new_key_already_set_elsewhere_is_refused_before_saving()
    {
        var bindings = new Dictionary<string, string> { [HotkeyAction.Mute] = "Ctrl+Alt+M" };
        Assert.Contains("already set for Mute or unmute", HotkeyPlan.CheckNew(HotkeyAction.PushToTalk, Key("Ctrl+Alt+M"), bindings));
        // Setting the same key again on its own action is fine.
        Assert.Null(HotkeyPlan.CheckNew(HotkeyAction.Mute, Key("Ctrl+Alt+M"), bindings));
        Assert.Null(HotkeyPlan.CheckNew(HotkeyAction.PushToTalk, Key("F13"), bindings));
    }

    [Fact]
    public void Setting_and_clearing_keys_edits_a_copy()
    {
        var first = HotkeyPlan.With(null, HotkeyAction.Mute, Key("Ctrl+Alt+M"));
        Assert.Equal("Ctrl+Alt+M", first![HotkeyAction.Mute]);
        var second = HotkeyPlan.With(first, HotkeyAction.Monitor, Key("F14"));
        Assert.Single(first);
        Assert.Equal(2, second!.Count);
        Assert.Null(HotkeyPlan.With(first, HotkeyAction.Mute, null));
    }

    [Fact]
    public void Pad_actions_carry_the_sound_id_and_name()
    {
        Assert.Equal("pad:abc", HotkeyAction.Pad("abc"));
        Assert.Equal("abc", HotkeyAction.PadId("pad:abc"));
        Assert.Null(HotkeyAction.PadId(HotkeyAction.Mute));
        Assert.Equal("Play Airhorn", HotkeyAction.Title("pad:abc", id => id == "abc" ? "Airhorn" : null));
        Assert.Equal("Push to talk", HotkeyAction.Title(HotkeyAction.PushToTalk));
    }

    [Fact]
    public void Mute_toggles_from_the_last_wish_not_the_engines_stale_state()
    {
        var intent = new HotkeyIntent();
        intent.ToggleMute(currentlyMuted: false);
        // A second press before the first was sent cancels it.
        intent.ToggleMute(currentlyMuted: false);
        Assert.Null(intent.TakeMute(currentlyMuted: false));

        intent.ToggleMute(currentlyMuted: false);
        Assert.True(intent.TakeMute(currentlyMuted: false));
        Assert.Null(intent.Mute);
    }

    [Fact]
    public void Push_to_talk_unmutes_while_held_and_mutes_on_release_even_if_the_release_comes_while_busy()
    {
        var intent = new HotkeyIntent();
        intent.Talk();
        Assert.True(intent.Talking);
        Assert.False(intent.TakeMute(currentlyMuted: true));
        // Let go while the unmute is still being sent: the wish waits.
        intent.StopTalking();
        Assert.False(intent.Talking);
        Assert.True(intent.Mute);
        Assert.True(intent.TakeMute(currentlyMuted: false));
        // A release with no press before it changes nothing.
        intent.StopTalking();
        Assert.Null(intent.Mute);
    }

    [Fact]
    public void A_wish_that_matches_the_engine_sends_nothing()
    {
        var intent = new HotkeyIntent();
        intent.ToggleMonitor(currentlyOn: false);
        Assert.Null(intent.TakeMonitor(currentlyOn: true));
        Assert.Null(intent.Monitor);
        intent.ToggleMonitor(currentlyOn: true);
        Assert.False(intent.TakeMonitor(currentlyOn: true));
    }
}
