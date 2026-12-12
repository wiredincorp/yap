using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>Finding virtual cables among Windows endpoints and deciding what setup still needs.</summary>
public sealed class CableSetupTests
{
    private static CableEndpoint Playback(string name, string id = "play", bool enabled = true, int rate = 48_000, int channels = 2,
        float? level = 0, float min = -96, float max = 0, bool muted = false) =>
        new(id, name, true, enabled, rate, channels, enabled ? level : null, min, max, muted);

    private static CableEndpoint Recording(string name, string id = "rec", bool enabled = true, int rate = 48_000, int channels = 2,
        float? level = 0, float min = -96, float max = 30, bool muted = false) =>
        new(id, name, false, enabled, rate, channels, enabled ? level : null, min, max, muted);

    private static Cable Steam(CableEndpoint? playback = null, CableEndpoint? recording = null) =>
        CableSetup.FindCables([
            playback ?? Playback("Speakers (Steam Streaming Microphone)"),
            recording ?? Recording("Microphone (Steam Streaming Microphone)")]).Single();

    [Theory]
    [InlineData("Speakers (Steam Streaming Microphone)", "Speakers", "Steam Streaming Microphone")]
    [InlineData("CABLE Input (2- VB-Audio Virtual Cable)", "CABLE Input", "2- VB-Audio Virtual Cable")]
    [InlineData("Line (Scarlett (2nd Gen))", "Line", "Scarlett (2nd Gen)")]
    [InlineData("Headphones", "Headphones", "")]
    public void Endpoint_names_split_into_label_and_device(string name, string label, string device) =>
        Assert.Equal((label, device), CableSetup.SplitName(name));

    [Fact]
    public void Cables_are_paired_and_ordinary_devices_and_mixers_are_ignored()
    {
        var cables = CableSetup.FindCables([
            Playback("Speakers (3- Focusrite USB Audio)", "focusrite-out"),
            Recording("Analogue 1 + 2 (3- Focusrite USB Audio)", "focusrite-in"),
            Playback("Speakers (Steam Streaming Speakers)", "steam-speakers"),
            Playback("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)", "vm-in"),
            Recording("VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)", "vm-out"),
            Playback("CABLE Input (2- VB-Audio Virtual Cable)", "vb-in"),
            Recording("CABLE Output (2- VB-Audio Virtual Cable)", "vb-out"),
            Playback("Speakers (Steam Streaming Microphone)", "steam-in", enabled: false),
            Recording("Microphone (Steam Streaming Microphone)", "steam-out", enabled: false),
        ]);

        // Usable cables come first; the duplicate-device number is dropped from the name.
        Assert.Equal(["VB-Audio Virtual Cable", "Steam Streaming Microphone"], cables.Select(c => c.Name));
        Assert.Equal(("vb-in", "vb-out"), (cables[0].Playback.Id, cables[0].Recording.Id));
        Assert.False(cables[0].CopiesWithoutConverting);
        Assert.True(cables[1].CopiesWithoutConverting);
        Assert.False(cables[1].Enabled);
    }

    [Fact]
    public void Lines_of_one_multi_line_cable_pair_by_label()
    {
        var cables = CableSetup.FindCables([
            Playback("Line 1 (Virtual Audio Cable)", "p1"), Playback("Line 2 (Virtual Audio Cable)", "p2"),
            Recording("Line 2 (Virtual Audio Cable)", "r2"), Recording("Line 1 (Virtual Audio Cable)", "r1"),
        ]);

        Assert.Equal([("p1", "r1"), ("p2", "r2")], cables.Select(c => (c.Playback.Id, c.Recording.Id)));
        Assert.Equal("Virtual Audio Cable · Line 1", cables[0].Name);
    }

    [Fact]
    public void The_cable_in_use_wins_over_the_preferred_and_the_first()
    {
        var cables = CableSetup.FindCables([
            Playback("CABLE Input (VB-Audio Virtual Cable)", "vb-in"), Recording("CABLE Output (VB-Audio Virtual Cable)", "vb-out"),
            Playback("Speakers (Steam Streaming Microphone)", "steam-in"), Recording("Microphone (Steam Streaming Microphone)", "steam-out"),
        ]);

        Assert.Equal("steam-in", CableSetup.Choose(cables, null)!.Playback.Id);
        Assert.Equal("vb-in", CableSetup.Choose(cables, "focusrite", "vb-in")!.Playback.Id);
        Assert.Equal("steam-in", CableSetup.Choose(cables, "STEAM-IN", "vb-in")!.Playback.Id);
        Assert.Null(CableSetup.Choose([], "steam-in"));
    }

    [Fact]
    public void Without_a_cable_the_user_is_pointed_to_one()
    {
        var status = CableSetup.Evaluate(null, "focusrite", running: true, muted: false);

        Assert.Equal((CableStage.NoCable, CableAction.GetCable), (status.Stage, status.Primary));
        Assert.Equal("Set up a cable", status.PrimaryLabel);
        Assert.StartsWith("A virtual cable gives", status.Summary);
        Assert.False(status.Working);
    }

    [Fact]
    public void A_cable_that_is_off_or_unused_offers_one_step_to_use_it()
    {
        var off = CableSetup.Evaluate(Steam(Playback("Speakers (Steam Streaming Microphone)", enabled: false)), "focusrite", true, false);
        var unused = CableSetup.Evaluate(Steam(), "focusrite", true, false);
        // Selected as the output but turned off since: still needs turning on.
        var selectedButOff = CableSetup.Evaluate(Steam(recording: Recording("Microphone (Steam Streaming Microphone)", enabled: false)), "play", true, false);

        Assert.Equal((CableStage.TurnedOff, CableAction.Use), (off.Stage, off.Primary));
        Assert.Equal((CableStage.Ready, CableAction.Use), (unused.Stage, unused.Primary));
        Assert.Equal(CableStage.TurnedOff, selectedButOff.Stage);
        Assert.Empty(unused.Checks);
    }

    [Fact]
    public void A_routed_healthy_cable_is_working()
    {
        var status = CableSetup.Evaluate(Steam(), "PLAY", running: true, muted: false);

        Assert.Equal(CableStage.Routed, status.Stage);
        Assert.True(status.Working);
        Assert.All(status.Checks, check => Assert.True(check.Ok));
        Assert.Contains(status.Checks, check => check.Text == "Both sides of the cable use 48 kHz stereo");
        Assert.Equal(CableAction.None, status.Primary);
    }

    [Fact]
    public void Every_problem_met_during_manual_setup_is_named_with_its_fix()
    {
        // The state this cable was found in: mismatched sides and a +30 dB microphone, with yap muted.
        var cable = Steam(recording: Recording("Microphone (Steam Streaming Microphone)", rate: 44_100, channels: 1, level: 30));

        var status = CableSetup.Evaluate(cable, "play", running: false, muted: true);

        Assert.False(status.Working);
        Assert.Equal(
            [CableAction.Start, CableAction.Unmute, CableAction.MatchFormats, CableAction.ResetLevels],
            status.Checks.Where(check => !check.Ok).Select(check => check.Fix));
        Assert.Contains(status.Checks, check => check.Text.Contains("48 kHz stereo and 44.1 kHz mono"));
        Assert.Contains(status.Checks, check => check.Text.Contains("30 dB too high"));
        Assert.All(status.Checks.Where(check => !check.Ok), check => Assert.False(string.IsNullOrEmpty(check.FixLabel)));
    }

    [Fact]
    public void Levels_are_judged_against_the_point_where_sound_passes_unchanged()
    {
        // VB-CABLE's microphone tops out at 0 dB, so 100% is normal there.
        Assert.Equal(0, Recording("x", max: 0).NormalLevelDb);
        Assert.Equal(-3, Recording("x", min: -96, max: -3).NormalLevelDb);

        var quiet = CableSetup.Evaluate(Steam(Playback("Speakers (Steam Streaming Microphone)", level: -20)), "play", true, false);
        var trimmed = CableSetup.Evaluate(Steam(recording: Recording("Microphone (Steam Streaming Microphone)", level: -3)), "play", true, false);
        var mutedSide = CableSetup.Evaluate(Steam(recording: Recording("Microphone (Steam Streaming Microphone)", muted: true)), "play", true, false);

        Assert.Contains(quiet.Checks, check => !check.Ok && check.Text.Contains("playback level is 20 dB too low"));
        Assert.True(trimmed.Working);
        Assert.Contains(mutedSide.Checks, check => !check.Ok && check.Fix == CableAction.ResetLevels && check.Text.Contains("muted in Windows"));
    }

    [Fact]
    public void A_converting_cable_is_not_asked_to_match_formats()
    {
        var cable = CableSetup.FindCables([
            Playback("CABLE Input (VB-Audio Virtual Cable)"),
            Recording("CABLE Output (VB-Audio Virtual Cable)", rate: 44_100, max: 0)]).Single();

        var status = CableSetup.Evaluate(cable, "play", true, false);

        Assert.True(status.Working);
        Assert.DoesNotContain(status.Checks, check => check.Text.Contains("format", StringComparison.OrdinalIgnoreCase));
    }

    [Fact]
    public void The_mixer_hint_shows_until_the_route_is_set_up()
    {
        var ready = CableSetup.Evaluate(Steam(), "speakers", running: false, muted: true);
        var none = CableSetup.Evaluate(null, "speakers", running: false, muted: true);
        var routed = CableSetup.Evaluate(Steam(), "play", running: false, muted: true);

        Assert.True(CableSetup.ShowMixerHint(connected: true, dismissed: false, machineNoticesAllowed: true, ready));
        Assert.True(CableSetup.ShowMixerHint(true, false, true, none));
        // Routed counts even while stopped or muted: the card's checklist covers those.
        Assert.False(CableSetup.ShowMixerHint(true, false, true, routed));
        Assert.False(routed.Working);
    }

    [Fact]
    public void The_mixer_hint_waits_for_the_engine_and_the_first_look_and_respects_dismissal_and_test_sessions()
    {
        var ready = CableSetup.Evaluate(Steam(), null, running: false, muted: false);

        Assert.False(CableSetup.ShowMixerHint(connected: false, dismissed: false, machineNoticesAllowed: true, ready));
        Assert.False(CableSetup.ShowMixerHint(true, false, true, status: null));
        Assert.False(CableSetup.ShowMixerHint(true, dismissed: true, true, ready));
        Assert.False(CableSetup.ShowMixerHint(true, false, machineNoticesAllowed: false, ready));
    }

    [Fact]
    public void Stand_in_endpoints_read_from_camel_case_json_with_optional_levels()
    {
        var endpoints = CableSetup.ParseEndpoints("""
            [
              { "id": "test-play", "name": "Line (yap Test Virtual Cable)", "playback": true, "enabled": true, "sampleRate": 48000, "channels": 2 },
              { "id": "test-rec", "name": "Line (yap Test Virtual Cable)", "playback": false, "enabled": true, "sampleRate": 48000, "channels": 2,
                "levelDb": -3, "levelMinDb": -96, "levelMaxDb": 0, "muted": true }
            ]
            """);

        var cable = CableSetup.FindCables(endpoints).Single();
        Assert.Equal(("yap Test Virtual Cable", "test-play", "test-rec"), (cable.Name, cable.Playback.Id, cable.Recording.Id));
        Assert.Null(cable.Playback.LevelDb);
        Assert.Equal((-3f, true), (cable.Recording.LevelDb, cable.Recording.Muted));
        Assert.Equal(CableStage.Ready, CableSetup.Evaluate(cable, null, true, false).Stage);
    }

    [Theory]
    [InlineData("null")]
    [InlineData("{}")]
    [InlineData("[{\"id\": 3}]")]
    public void Stand_in_endpoints_that_are_not_an_array_of_endpoints_are_refused(string json) =>
        Assert.ThrowsAny<System.Text.Json.JsonException>(() => CableSetup.ParseEndpoints(json));

    [Fact]
    public void Steam_streaming_speakers_is_not_offered_as_a_cable()
    {
        // Its recording side stays silent while sound plays into its speakers.
        Assert.Empty(CableSetup.FindCables([
            Playback("Speakers (Steam Streaming Speakers)", "ssp-play"),
            Recording("Internal AUX Jack (Steam Streaming Speakers)", "ssp-rec")]));
    }

    [Fact]
    public void The_switcher_names_the_cable_in_use_and_what_choosing_another_does()
    {
        var cables = CableSetup.FindCables([
            Playback("CABLE Input (VB-Audio Virtual Cable)", "vb-in"), Recording("CABLE Output (VB-Audio Virtual Cable)", "vb-out"),
            Playback("Speakers (Steam Streaming Microphone)", "steam-in", enabled: false),
            Recording("Microphone (Steam Streaming Microphone)", "steam-out", enabled: false),
        ]);
        var (vb, steam) = (cables[0], cables[1]);

        Assert.Null(CableSetup.InUse(cables, "headphones"));
        Assert.Null(CableSetup.InUse(cables, null));
        Assert.Same(vb, CableSetup.InUse(cables, "VB-IN"));

        Assert.Equal("In use. Other apps choose CABLE Output (VB-Audio Virtual Cable).", CableSetup.Describe(vb, "vb-in"));
        Assert.Equal("Other apps would choose CABLE Output (VB-Audio Virtual Cable).", CableSetup.Describe(vb, "headphones"));
        Assert.StartsWith("Turned off in Windows; yap turns it on.", CableSetup.Describe(steam, "vb-in"));

        Assert.Equal("Turn on and use", CableSetup.SwitchLabel(steam, usingAnotherCable: true));
        Assert.Equal("Switch to this", CableSetup.SwitchLabel(vb, usingAnotherCable: true));
        Assert.Equal("Use instead", CableSetup.SwitchLabel(vb, usingAnotherCable: false));
    }

    [Fact]
    public void An_unplugged_input_is_not_reported_as_working()
    {
        // The engine keeps retrying ("recovering"), which counts as running, but nothing reaches the cable.
        var status = CableSetup.Evaluate(Steam(), "play", running: true, muted: false, inputDeviceId: "focusrite",
            audioProblem: "failed to open 'Analogue 1 + 2 (3- Focusrite USB Audio)':  (0x88890004)");
        Assert.False(status.Working);
        var check = Assert.Single(status.Checks, c => !c.Ok);
        Assert.StartsWith("Analogue 1 + 2 (3- Focusrite USB Audio) is not available", check.Text);
        Assert.Equal(CableAction.ChooseInput, check.Fix);
        Assert.DoesNotContain(status.Checks, c => c.Text == "Audio is running");

        var other = CableSetup.Evaluate(Steam(), "play", true, false, "focusrite", "there is no default input device");
        Assert.Contains(other.Checks, c => c.Text.StartsWith("Audio cannot run (there is no default input device)"));
        // A stopped engine's last error is not a current problem; Start is the fix.
        Assert.Equal(CableAction.Start, CableSetup.Evaluate(Steam(), "play", false, false, "focusrite", null).Checks[0].Fix);
    }

    [Fact]
    public void A_stuck_device_says_to_replug_it_whatever_its_driver()
    {
        var input = CableSetup.Evaluate(Steam(), "play", running: true, muted: false, inputDeviceId: "audient",
            audioProblem: "the input device 'Mic | Line 1/2 (Audient EVO8)' keeps stopping; unplug it and plug it back in, or switch it off and on");
        var check = Assert.Single(input.Checks, c => !c.Ok);
        Assert.Equal("Mic | Line 1/2 (Audient EVO8) keeps stopping, so other apps hear nothing. Unplug it and plug it back in, or switch it off and on, and yap starts again by itself", check.Text);
        Assert.Equal(CableAction.ChooseInput, check.Fix);

        // A stuck output is the cable itself: choosing another input would not help.
        var output = CableSetup.Evaluate(Steam(), "play", true, false, "audient",
            "the output device 'Speakers (Steam Streaming Microphone)' keeps stopping; unplug it and plug it back in, or switch it off and on");
        var outputCheck = Assert.Single(output.Checks, c => !c.Ok);
        Assert.StartsWith("Speakers (Steam Streaming Microphone) keeps stopping", outputCheck.Text);
        Assert.Equal(CableAction.None, outputCheck.Fix);

        Assert.Null(CableSetup.StuckDevice("the input device stopped responding"));
        Assert.Null(CableSetup.StuckDevice("failed to open 'Mic': gone"));
    }

    [Fact]
    public void Listening_to_the_cable_it_sends_to_is_reported()
    {
        // With the interface unplugged, Windows default input can be the cable's own microphone.
        var status = CableSetup.Evaluate(Steam(), "play", running: true, muted: false, inputDeviceId: "REC");
        Assert.False(status.Working);
        var check = Assert.Single(status.Checks, c => !c.Ok);
        Assert.Equal("yap's Input is Microphone (Steam Streaming Microphone), the cable it sends to, so it would hear itself", check.Text);
        Assert.Equal(CableAction.ChooseInput, check.Fix);
        Assert.True(CableSetup.Evaluate(Steam(), "play", true, false, "focusrite").Working);
    }
}
/// <summary>The "Discord can hear you" verdict from the engine's cable check.</summary>
public sealed class CableHearingTests
{
    private const string Mic = "Microphone (Steam Streaming Microphone)";
    private static CableHearing At(ulong heard, ulong missed, float? delay = null) => new(true, heard, missed, delay, "{rec}");

    [Fact]
    public void A_cable_check_does_not_claim_to_verify_the_Discord_input()
    {
        var (verdict, text) = CableSetup.JudgeHearing(At(4, 9), At(5, 9, 38.4f), false, TimeSpan.FromSeconds(2), Mic);
        Assert.Equal(Hearing.Heard, verdict);
        Assert.DoesNotContain("Discord can hear you", text);
        Assert.Contains($"Your voice reaches {Mic}", text);
        Assert.Contains("38 ms", text);
    }

    [Fact]
    public void Sound_that_keeps_missing_the_recording_side_is_reported()
    {
        Assert.Equal(Hearing.Listening, CableSetup.JudgeHearing(At(0, 0), At(0, 2), false, TimeSpan.FromSeconds(3), Mic).Verdict);
        var (verdict, text) = CableSetup.JudgeHearing(At(0, 0), At(0, 3), false, TimeSpan.FromSeconds(4), Mic);
        Assert.Equal(Hearing.NotHeard, verdict);
        Assert.Contains("muted in Windows", text);
    }

    [Fact]
    public void Without_sound_the_check_asks_for_some()
    {
        Assert.Equal(Hearing.NeedsSound, CableSetup.JudgeHearing(At(0, 0), At(0, 0), true, TimeSpan.Zero, Mic).Verdict);
        Assert.Equal(Hearing.Listening, CableSetup.JudgeHearing(At(0, 0), At(0, 0), false, TimeSpan.FromSeconds(5), Mic).Verdict);
        Assert.Equal(Hearing.NeedsSound, CableSetup.JudgeHearing(At(0, 0), At(0, 0), false, CableSetup.HearingPatience, Mic).Verdict);
        // Counts from before this check do not count.
        Assert.Equal(Hearing.Listening, CableSetup.JudgeHearing(At(7, 7), At(7, 7), false, TimeSpan.FromSeconds(1), Mic).Verdict);
    }
}
