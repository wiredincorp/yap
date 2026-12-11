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
    public void TheSecondInputSaysWhatItNeedsAndWhereItGoes()
    {
        Assert.StartsWith("Off", ChannelStrips.Status(Input(enabled: false), [], true));
        Assert.Equal("Choose the input to mix in", ChannelStrips.Status(Input(device: null), [], true));
        Assert.Equal("Starts when audio does", ChannelStrips.Status(Input(), [], false));
        Assert.Equal("Mic 2 goes to your mic and your monitor", ChannelStrips.Status(Input(running: true), [], true));
        Assert.Equal("Windows could not open that input", ChannelStrips.Status(Input(error: "Windows could not open that input"), [], true));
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
    }
}
