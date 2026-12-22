using System.Text.Json;
using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class ChannelStripsTests
{
    private static readonly ChainConfig NoChain = new(false, []);

    private static ChannelInfo Group(string id, string name = "Music", bool muted = false) =>
        new(id, ChannelKind.Apps, name, 1, muted, NoChain, Monitored: false, Peak: 0);

    private static ChannelInfo Input(bool enabled = true, string? device = "mic-2", bool running = false, string? error = null) =>
        new("input2", ChannelKind.Input, "Second input", 1, false, NoChain, Monitored: true, Peak: 0,
            Enabled: enabled, DeviceId: device, DeviceName: "Mic 2", Buffer: InputBuffer.Steady, BufferMs: 40, Running: running, Error: error);

    private static AppAudioInfo App(string exe, string name, bool enabled = true, string? group = null) =>
        new(exe, name, true, true, enabled, 1, true, null, 0, null, group);

    private static EffectConfig Effect(EffectKind kind, bool enabled = true) =>
        new() { Kind = kind, Enabled = enabled };

    [Fact]
    public void LevelsAreShownAsPercentagesUpToTwoHundred()
    {
        Assert.Equal(100, ChannelStrips.Percent(1));
        Assert.Equal(50, ChannelStrips.Percent(0.5f));
        // The engine allows more; the slider stops at 200 %.
        Assert.Equal(200, ChannelStrips.Percent(4));
        Assert.Equal(0.75, ChannelStrips.Level(75));
        Assert.Equal(2, ChannelStrips.Level(500));
        Assert.Equal(1, ChannelStrips.Level(double.NaN));
        Assert.Equal(1, ChannelStrips.MeterFraction(1));
        Assert.Equal(0, ChannelStrips.MeterFraction(0));
        Assert.InRange(ChannelStrips.MeterFraction(0.0631f), 0.49, 0.51); // -24 dB
    }

    [Fact]
    public void EffectsAreSummedUpInAFewWords()
    {
        Assert.Equal("No effects", ChannelStrips.Effects(NoChain));
        Assert.Equal("EQ, Compressor", ChannelStrips.Effects(new(false, [Effect(EffectKind.Equalizer), Effect(EffectKind.Compressor)])));
        Assert.Equal("3 effects", ChannelStrips.Effects(new(false, [Effect(EffectKind.Gain), Effect(EffectKind.HighPass), Effect(EffectKind.Limiter)])));
        Assert.Equal("Gate", ChannelStrips.Effects(new(false, [Effect(EffectKind.Gate), Effect(EffectKind.Limiter, enabled: false)])));
        Assert.Equal("1 effect, bypassed", ChannelStrips.Effects(new(true, [Effect(EffectKind.Gain)])));
        Assert.Equal(0, ChannelStrips.ActiveEffects(new(true, [Effect(EffectKind.Gain)])));
        Assert.Equal(1, ChannelStrips.ActiveEffects(new(false, [Effect(EffectKind.Gain), Effect(EffectKind.Gate, enabled: false)])));
    }

    [Fact]
    public void AGroupListsItsRoutedAppsAndTheDefaultGroupTakesAppsWithoutOne()
    {
        var apps = new[]
        {
            App("spotify.exe", "Spotify", group: "group-1"),
            App("game.exe", "Game"),
            App("discord.exe", "Discord", enabled: false),
        };
        Assert.Equal(["Spotify"], ChannelStrips.Members(Group("group-1"), apps));
        Assert.Equal(["Game"], ChannelStrips.Members(Group("apps", "App audio"), apps));
        Assert.Equal("Spotify", ChannelStrips.Status(Group("group-1"), apps, true));
        Assert.Equal("Muted · Spotify", ChannelStrips.Status(Group("group-1", muted: true), apps, true));
        Assert.StartsWith("No apps yet", ChannelStrips.Status(Group("group-2"), apps, true));
        Assert.Equal("A, B and 2 more", ChannelStrips.MemberText(["A", "B", "C", "D"]));
    }

    [Fact]
    public void MixerHidesOnlyTheUnusedDefaultAppGroup()
    {
        var group = Group("apps") with { Stream = 1, Monitor = 0 };
        AppAudioInfo[] apps = [App("call.exe", "Call", enabled: false), App("game.exe", "Game", group: "games")];
        Assert.False(ChannelStrips.ShowGroup(group, apps, advanced: false));
        Assert.True(ChannelStrips.ShowGroup(group, apps, advanced: true));
        Assert.True(ChannelStrips.ShowGroup(Group("music"), [], false));
        Assert.True(ChannelStrips.ShowGroup(group, [App("music.exe", "Music")], false));
        Assert.True(ChannelStrips.ShowGroup(group, [App("music.exe", "Music", group: "apps")], false));
        Assert.True(ChannelStrips.ShowGroup(group with { Muted = true }, [], false));
        Assert.True(ChannelStrips.ShowGroup(group with { Level = 0.7f }, [], false));
        Assert.True(ChannelStrips.ShowGroup(group with { Stream = 0 }, [], false));
        Assert.True(ChannelStrips.ShowGroup(group with { Monitor = 1 }, [], false));
        Assert.True(ChannelStrips.ShowGroup(group with { Chain = new(true, [Effect(EffectKind.Gain)]) }, [], false));
    }

    [Fact]
    public void TheSecondInputSaysWhatItNeedsAndWhereItGoes()
    {
        Assert.StartsWith("Off", ChannelStrips.Status(Input(enabled: false), [], true));
        Assert.Equal("Choose the input to mix in", ChannelStrips.Status(Input(device: null), [], true));
        Assert.Equal("Starts when audio does", ChannelStrips.Status(Input(), [], false));
        Assert.Equal("Mic 2 goes to your mic and your monitor", ChannelStrips.Status(Input(running: true), [], true));
        Assert.Equal("Windows could not open that input", ChannelStrips.Status(Input(error: "Windows could not open that input"), [], true));
    }

    [Fact]
    public void EachMixLevelIsAPercentageAndSaysWhereTheSoundGoes()
    {
        Assert.Equal(100, ChannelStrips.MixPercent(1));
        Assert.Equal(100, ChannelStrips.MixPercent(3));
        Assert.Equal(0, ChannelStrips.MixPercent(float.NaN));
        Assert.Equal(0.4, ChannelStrips.MixLevel(40));
        Assert.Equal(1, ChannelStrips.MixLevel(150));
        Assert.Equal(1, ChannelStrips.MixLevel(double.NaN));

        // An engine without mixes: the fixed routing, from "monitored".
        Assert.Equal((1f, 0f), ChannelStrips.Mix(Group("apps")));
        Assert.Equal((1f, 1f), ChannelStrips.Mix(Input()));
        // With mixes: the engine's levels.
        var monitorOnly = Input(running: true) with { Stream = 0, Monitor = 0.5f };
        Assert.Equal((0f, 0.5f), ChannelStrips.Mix(monitorOnly));
        Assert.Equal("Mic 2 goes to your monitor only, not your mic", ChannelStrips.Status(monitorOnly, [], true));
        Assert.Equal("Mic 2 goes to neither your mic nor your monitor", ChannelStrips.Status(monitorOnly with { Monitor = 0 }, [], true));
        Assert.Equal("your mic only, not your monitor", ChannelStrips.Where(1, 0));

        // An app group's monitor level warns that the apps would play twice.
        Assert.Contains("twice", ChannelStrips.MixTip(ChannelKind.Apps, monitor: true));
        Assert.DoesNotContain("twice", ChannelStrips.MixTip(ChannelKind.Soundboard, monitor: true));
        Assert.Contains("stream", ChannelStrips.MixTip(null, monitor: false));
    }

    [Fact]
    public void TheMicSaysWhereItGoesOnlyWhenThatIsUnusual()
    {
        var state = JsonSerializer.Deserialize("""{"status":"running","settings":{"muted":false}}""", EngineJsonContext.Default.AudioState);
        Assert.NotNull(state);
        Assert.StartsWith("Effects on your voice", ChannelStrips.MicStatus(state));
        Assert.StartsWith("Effects on your voice", ChannelStrips.MicStatus(state, new MicMix(1, 1)));
        Assert.StartsWith("Goes to your mic only, not your monitor", ChannelStrips.MicStatus(state, new MicMix(1, 0)));
    }

    [Fact]
    public void BufferChoicesSayWhatTheyTradeAndSteadyIsTheDefault()
    {
        Assert.Equal([InputBuffer.Quick, InputBuffer.Balanced, InputBuffer.Steady], ChannelStrips.Buffers.Select(b => b.Buffer));
        Assert.Contains("default", ChannelStrips.Buffers[^1].Label);
        Assert.Contains("crackle", ChannelStrips.Buffers[0].Tip);
    }

    [Fact]
    public void GroupNamesAreTrimmedAndBounded()
    {
        Assert.Null(ChannelStrips.GroupName("   "));
        Assert.Equal("Music", ChannelStrips.GroupName("  Music "));
        Assert.Equal(40, ChannelStrips.GroupName(new string('x', 60))!.Length);
    }

    [Fact]
    public void ChannelsReadAndPatchesWriteTheEnginesJson()
    {
        const string json = """
            {"channels":[
              {"id":"soundboard","kind":"soundboard","name":"Soundboard","level":1.0,"muted":false,"chain":{"bypassed":false,"effects":[]},"monitored":true,"peak":0.5},
              {"id":"input2","kind":"input","name":"Second input","level":1.0,"muted":true,"chain":{"bypassed":false,"effects":[{"kind":"noiseSuppression","enabled":true}]},"monitored":true,"peak":0,
               "enabled":true,"deviceId":"x","buffer":"quick","bufferMs":15,"running":false,"error":null}
            ],"running":true}
            """;
        var list = JsonSerializer.Deserialize(json, EngineJsonContext.Default.ChannelList)!;
        Assert.Equal(ChannelKind.Soundboard, list.Channels[0].Kind);
        Assert.Equal(InputBuffer.Quick, list.Channels[1].Buffer);
        Assert.Equal(EffectKind.NoiseSuppression, list.Channels[1].Chain.Effects[0].Kind);

        var patch = JsonSerializer.Serialize(new ChannelPatch("input2", Buffer: InputBuffer.Balanced, Muted: false), EngineJsonContext.Default.ChannelPatch);
        Assert.Equal("""{"id":"input2","muted":false,"buffer":"balanced"}""", patch);
        // An engine from before the mixes has no levels for them.
        Assert.Null(list.Channels[0].Stream);
        Assert.Null(list.Mic);

        const string mixes = """
            {"channels":[
              {"id":"apps","kind":"apps","name":"App audio","level":1.0,"muted":false,"chain":{"bypassed":false,"effects":[]},"stream":0.0,"monitor":0.5,"monitored":true,"peak":0}
            ],"running":false,"mic":{"stream":1.0,"monitor":0.25}}
            """;
        list = JsonSerializer.Deserialize(mixes, EngineJsonContext.Default.ChannelList)!;
        Assert.Equal(0f, list.Channels[0].Stream);
        Assert.Equal(0.5f, list.Channels[0].Monitor);
        Assert.Equal(new MicMix(1, 0.25f), list.Mic);
        patch = JsonSerializer.Serialize(new ChannelPatch("mic", Monitor: 0.5), EngineJsonContext.Default.ChannelPatch);
        Assert.Equal("""{"id":"mic","monitor":0.5}""", patch);
    }

    [Fact]
    public void Console_strips_fit_width_label_tags_subs_call_apps_and_peaks()
    {
        Assert.Equal(ChannelStrips.StripWidth, ChannelStrips.StripWidthFor(800, 4));
        Assert.Equal(ChannelStrips.MinStripWidth, ChannelStrips.StripWidthFor(200, 4));
        Assert.InRange(ChannelStrips.StripWidthFor(480, 4), ChannelStrips.MinStripWidth, ChannelStrips.StripWidth);
        Assert.Equal(ChannelStrips.StripWidth, ChannelStrips.StripWidthFor(double.NaN, 3));

        Assert.Equal("MIC", ChannelStrips.Tag(null));
        Assert.Equal("IN2", ChannelStrips.Tag(ChannelKind.Input));
        Assert.Equal("SFX", ChannelStrips.Tag(ChannelKind.Soundboard));
        Assert.Equal("APP", ChannelStrips.Tag(ChannelKind.Apps));

        var sfx = new ChannelInfo("soundboard", ChannelKind.Soundboard, "Soundboard", 1, false, NoChain, true, 0);
        Assert.Equal("No sounds yet", ChannelStrips.Sub(sfx, [], 0));
        Assert.Equal("1 sound", ChannelStrips.Sub(sfx, [], 1));
        Assert.Equal("24 sounds", ChannelStrips.Sub(sfx, [], 24));
        Assert.Equal("Muted", ChannelStrips.Sub(sfx with { Muted = true }, [], 24));

        var apps = new[]
        {
            App("spotify.exe", "Spotify", group: "apps"),
            App("chrome.exe", "Chrome", group: "apps"),
            App("game.exe", "Game", group: "apps"),
        };
        Assert.Equal("Spotify +2", ChannelStrips.Sub(Group("apps"), apps, 0));
        Assert.Equal("Spotify, Chrome", ChannelStrips.Sub(Group("apps"), apps[..2], 0));
        Assert.Equal("No apps yet", ChannelStrips.Sub(Group("apps"), [], 0));

        Assert.True(ChannelStrips.IsCallApp("Discord.exe"));
        Assert.True(ChannelStrips.IsCallApp("ms-teams.exe"));
        Assert.True(ChannelStrips.IsCallApp("Zoom.exe"));
        Assert.False(ChannelStrips.IsCallApp("Spotify.exe"));
        Assert.False(ChannelStrips.IsCallApp("obs64.exe"));

        Assert.Equal("OFF", ChannelStrips.Readout(0));
        Assert.Equal("75", ChannelStrips.Readout(75));
        Assert.Equal("−∞", ChannelStrips.PeakText(0));
        Assert.Equal("−∞", ChannelStrips.PeakText(float.NaN));
        Assert.Equal("0.0", ChannelStrips.PeakText(1f));
        Assert.Equal("−6.0", ChannelStrips.PeakText(0.501187f));
    }

    [Fact]
    public void Windows_session_grouping_names_icons_and_picker_rules_are_consistent()
    {
        // Own processes never appear as Windows mixer strips or picker choices.
        Assert.True(ChannelStrips.IsOwnProcess("yap.exe"));
        Assert.True(ChannelStrips.IsOwnProcess(@"C:\Program Files\yap\yap-engine.exe"));
        Assert.True(ChannelStrips.IsOwnProcess("MICCHAIN-ENGINE.EXE"));
        Assert.False(ChannelStrips.IsOwnProcess(@"C:\Apps\Spotify\Spotify.exe"));
        Assert.False(ChannelStrips.IsOwnProcess(null));

        // Multiple sessions from the same app on the same device share one strip key;
        // sessions on different devices stay distinct.
        var devA = "{0.0.0.00000000}.{aaaa}";
        var devB = "{0.0.0.00000000}.{bbbb}";
        Assert.Equal(
            ChannelStrips.SessionKey(devA, @"C:\Discord\Discord.exe", false, "inst-1"),
            ChannelStrips.SessionKey(devA, "discord.exe", false, "inst-2"));
        Assert.NotEqual(
            ChannelStrips.SessionKey(devA, "discord.exe", false, "inst-1"),
            ChannelStrips.SessionKey(devB, "discord.exe", false, "inst-2"));
        Assert.Equal(
            ChannelStrips.SessionKey(devA, null, true, "sys-1"),
            ChannelStrips.SessionKey(devA, null, true, "sys-2"));
        Assert.NotEqual(
            ChannelStrips.SessionKey(devA, null, false, "inst-1"),
            ChannelStrips.SessionKey(devA, null, false, "inst-2"));

        // Inactive System sounds only show for the default playback device.
        Assert.True(ChannelStrips.IncludeSystemSounds(devA, devA, active: false));
        Assert.False(ChannelStrips.IncludeSystemSounds(devB, devA, active: false));
        Assert.True(ChannelStrips.IncludeSystemSounds(devB, devA, active: true));

        // Friendly session names prefer version metadata and skip @ resource strings.
        Assert.Equal("System sounds", ChannelStrips.SessionDisplayName(true, "Ignored", "Ignored", null, null, 0));
        Assert.Equal("OBS Studio", ChannelStrips.SessionDisplayName(false, "OBS Studio", "OBS", @"C:\obs\obs64.exe", null, 42));
        Assert.Equal("Spotify", ChannelStrips.SessionDisplayName(false, " ", "Spotify", @"C:\Spotify\Spotify.exe", null, 42));
        Assert.Equal("helium", ChannelStrips.SessionDisplayName(false, null, null, @"C:\Helium\helium.exe", null, 42));
        Assert.Equal("My Player", ChannelStrips.SessionDisplayName(false, null, null, null, "My Player", 42));
        Assert.Equal("App 42", ChannelStrips.SessionDisplayName(false, null, null, null, "@%SystemRoot%\\AudioSrv.Dll,-202", 42));

        // Unassigned apps stay Windows-only (AssignedGroup null); assigned apps own their group and icon.
        var apps = new[]
        {
            new AppAudioInfo("discord.exe", "Discord", true, false, false, 1, false, null, 0, @"C:\Discord\Discord.exe", null),
            new AppAudioInfo("spotify.exe", "Spotify", false, false, true, 1, false, null, 0, @"C:\Spotify\Spotify.exe", "music"),
            new AppAudioInfo("helium.exe", "Helium", true, true, true, 1, true, null, 0, @"C:\Helium\helium.exe", "music"),
            new AppAudioInfo("yap.exe", "yap", true, true, false, 1, false, null, 0, @"C:\yap\yap.exe", null),
        };
        Assert.Null(ChannelStrips.AssignedGroup(ChannelStrips.SessionApp("discord.exe", apps)));
        Assert.Equal("music", ChannelStrips.AssignedGroup(ChannelStrips.SessionApp("helium.exe", apps)));
        // GroupIcon prefers running assigned apps over non-running ones.
        Assert.Equal(@"C:\Helium\helium.exe", ChannelStrips.GroupIcon("music", apps));
        Assert.Null(ChannelStrips.GroupIcon("apps", apps));

        // Picker candidates omit already-in-group apps and own processes, and keep call-app warning without em dashes.
        Assert.DoesNotContain('—', ChannelStrips.CallAppWarning);
        Assert.DoesNotContain('–', ChannelStrips.CallAppWarning);
        var candidates = ChannelStrips.PickerCandidates(apps, "apps");
        Assert.Equal(["helium.exe", "discord.exe", "spotify.exe"], candidates.Select(a => a.Exe));

        var groups = new[] { Group("apps", "App audio"), Group("music", "Music") };
        var (callSub, callWarn) = ChannelStrips.PickerSubtitle(apps[0], groups, null);
        Assert.True(callWarn);
        Assert.Equal(ChannelStrips.CallAppWarning, callSub);

        var assignedCall = apps[0] with { Enabled = true, Group = "music" };
        var (movedCallSub, movedCallWarn) = ChannelStrips.PickerSubtitle(assignedCall, groups, null);
        Assert.True(movedCallWarn);
        Assert.Contains("In Music", movedCallSub);
        Assert.Contains(ChannelStrips.CallAppWarning, movedCallSub);

        var (normalSub, normalWarn) = ChannelStrips.PickerSubtitle(apps[2], groups, null);
        Assert.False(normalWarn);
        Assert.Equal("In Music", normalSub);

        // Windows strip status and subtitle formatting.
        Assert.Equal("Muted", ChannelStrips.WindowsSessionSub(true, true, "Headphones"));
        Assert.Equal("Headphones", ChannelStrips.WindowsSessionSub(false, false, "Headphones"));
        Assert.Equal("Playing", ChannelStrips.WindowsSessionSub(false, true, null));
        Assert.Equal("Quiet", ChannelStrips.WindowsSessionSub(false, false, null));
        Assert.Equal("Playing · Headphones", ChannelStrips.WindowsSessionStatus(false, true, "Headphones"));
        Assert.Equal("Muted · Headphones", ChannelStrips.WindowsSessionStatus(true, true, "Headphones"));
    }
}
