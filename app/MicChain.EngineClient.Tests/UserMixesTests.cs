using System.Text.Json;
using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class UserMixesTests
{
    private static readonly ChainConfig NoChain = new(false, []);

    private static AudioDevice Output(string id, string name) => new(id, name, DataFlow.Render, false, false, null, null);

    private static UserMixInfo Mix(string id, string name, float mic = 1, Dictionary<string, float>? levels = null,
        bool muted = false, params MixOutputInfo[] outputs) =>
        new(id, name, muted, mic, levels ?? [], outputs);

    private static MixOutputInfo Playing(string id, string name, bool running = true, string? error = null) =>
        new(id, name, running, error, running ? 11.6f : null, running ? $"{id}-out" : null);

    [Fact]
    public void TheEnginesMixesAreRead()
    {
        const string json = """
            {"channels":[],"running":true,"mic":{"stream":1,"monitor":1},
             "mixes":[{"id":"mix-1","name":"Recording","muted":false,"mic":0.5,"levels":{"apps":0.25},
               "outputs":[{"deviceId":"c1","deviceName":"CABLE-A Input","running":true,"error":null,"latencyMs":12,"recordingId":"c1-out"}]}]}
            """;
        var list = JsonSerializer.Deserialize(json, EngineJsonContext.Default.ChannelList)!;
        var mix = Assert.Single(list.Mixes!);
        Assert.Equal(("Recording", 0.5f), (mix.Name, mix.Mic));
        Assert.Equal(0.25f, UserMixes.Level(mix, "apps"));
        Assert.Equal(0f, UserMixes.Level(mix, "soundboard"));
        Assert.Equal("c1-out", mix.Outputs[0].RecordingId);

        // An older engine has none.
        var old = JsonSerializer.Deserialize("""{"channels":[],"running":false}""", EngineJsonContext.Default.ChannelList)!;
        Assert.Null(old.Mixes);

        // A patch sends only what changes.
        var patch = JsonSerializer.Serialize(new MixPatch("mix-1", Levels: new Dictionary<string, double> { ["apps"] = 0.5 }), EngineJsonContext.Default.MixPatch);
        Assert.Equal("""{"id":"mix-1","levels":{"apps":0.5}}""", patch);
        patch = JsonSerializer.Serialize(new MixPatch("mix-1", Outputs: [new MixDevice("c1", "Cable")]), EngineJsonContext.Default.MixPatch);
        Assert.Equal("""{"id":"mix-1","outputs":[{"deviceId":"c1","deviceName":"Cable"}]}""", patch);
    }

    [Fact]
    public void ACableCarriesOneMixAndNeverTheStreamOrTheMonitor()
    {
        var devices = new[]
        {
            Output("speakers", "Speakers (Realtek)"),
            Output("c-a", "CABLE-A Input (VB-Audio Cable A)"),
            Output("c-b", "CABLE-B Input (VB-Audio Cable B)"),
            Output("main", "CABLE Input (VB-Audio Virtual Cable)"),
            Output("phones", "Headphones (EVO8)"),
            new AudioDevice("mic", "Microphone", DataFlow.Capture, false, false, null, null),
        };
        var chat = Mix("mix-1", "Chat", outputs: Playing("c-a", "CABLE-A Input"));
        var recording = Mix("mix-2", "Recording");
        IReadOnlyList<UserMixInfo> mixes = [chat, recording];
        var choices = UserMixes.Devices(devices, mixes, recording, mainOutput: "MAIN", monitor: "phones");

        // Playback devices only, cables first.
        Assert.Equal(5, choices.Count);
        Assert.StartsWith("CABLE", choices[0].Name);
        Assert.Equal("Speakers (Realtek)", choices[^1].Name);
        Assert.Equal("yap's stream plays here", choices.Single(c => c.Id == "main").Taken);
        Assert.Equal("your monitor plays here", choices.Single(c => c.Id == "phones").Taken);
        Assert.Equal("Chat plays here", choices.Single(c => c.Id == "c-a").Taken);
        Assert.Equal("what you hear plays here",
            UserMixes.Devices(devices, mixes, recording, "main", "phones", hearing: "C-B").Single(c => c.Id == "c-b").Taken);
        var free = choices.Single(c => c.Id == "c-b");
        Assert.Null(free.Taken);

        // Picking a free one adds it; a taken one is never added.
        Assert.Equal([new MixDevice("c-b", free.Name)], UserMixes.Toggle(recording, free, on: true));
        Assert.Empty(UserMixes.Toggle(recording, choices.Single(c => c.Id == "c-a"), on: true));

        // A chosen device is its own mix's to take off, even when it is missing.
        var gone = Mix("mix-1", "Chat", outputs: new MixOutputInfo("unplugged", "USB Cable", false));
        var listed = UserMixes.Devices(devices, [gone], gone, null, null);
        var missing = listed.Single(c => c.Id == "unplugged");
        Assert.True(missing.Chosen);
        Assert.Contains("USB Cable", missing.Name);
        Assert.Empty(UserMixes.Toggle(gone, missing, on: false));

        // At most four outputs.
        var full = Mix("mix-1", "Wide", outputs: [Playing("1", "1"), Playing("2", "2"), Playing("3", "3"), Playing("4", "4")]);
        Assert.Equal(4, UserMixes.Toggle(full, free, on: true).Count);
    }

    [Fact]
    public void StatusLinesSayWhatIsInAMixAndWhereItPlays()
    {
        IReadOnlyList<ChannelInfo> channels =
        [
            new("soundboard", ChannelKind.Soundboard, "Soundboard", 1, false, NoChain, true, 0),
            new("apps", ChannelKind.Apps, "App audio", 1, false, NoChain, false, 0),
            new("input2", ChannelKind.Input, "Second input", 1, false, NoChain, true, 0, Enabled: false),
        ];
        var levels = new Dictionary<string, float> { ["apps"] = 0.5f, ["input2"] = 1 };
        var mix = Mix("mix-1", "Recording", 1, levels);
        // The second input is off, so it is not listed.
        Assert.Equal("Mic 100%, App audio 50% · no output yet: pick a cable", UserMixes.Status(mix, channels, true));
        Assert.Equal("Muted · Silent: raise a level above · no output yet: pick a cable",
            UserMixes.Status(Mix("m", "Quiet", 0, muted: true), channels, true));

        var playing = Mix("mix-1", "Recording", 1, levels, outputs: Playing("c", "CABLE-A Input"));
        Assert.EndsWith("plays on CABLE-A Input", UserMixes.Status(playing, channels, true));
        Assert.EndsWith("starts when audio does", UserMixes.Status(playing, channels, false));
        // yap's mute silences every mix, and the mix says so; its own mute comes first.
        Assert.StartsWith("Muted with yap · Mic 100%", UserMixes.Status(playing, channels, true, yapMuted: true));
        Assert.StartsWith("Muted · ", UserMixes.Status(playing with { Muted = true }, channels, true, yapMuted: true));
        var broken = Mix("mix-1", "Recording", outputs: Playing("c", "CABLE-A Input", running: false, error: "Unavailable: device not found"));
        Assert.EndsWith("an output has a problem", UserMixes.Status(broken, channels, true));

        // The cable's recording side is named, never shown as an ID.
        AudioDevice[] devices = [new("C-OUT", "CABLE-A Output", DataFlow.Capture, false, false, null, null)];
        Assert.Equal("CABLE-A Input · 12 ms · other apps pick CABLE-A Output as their mic", UserMixes.OutputStatus(playing.Outputs[0], devices, true));
        Assert.Equal("CABLE-A Input · 12 ms", UserMixes.OutputStatus(playing.Outputs[0], [], true));
        Assert.Equal("CABLE-A Input: Unavailable: device not found", UserMixes.OutputStatus(broken.Outputs[0], devices, true));
        Assert.Equal("CABLE-A Input: starts when audio does", UserMixes.OutputStatus(new("c", "CABLE-A Input", false), devices, false));
        Assert.Contains("Recording", UserMixes.SendTip("Recording", null));
        Assert.Null(UserMixes.Name("   "));
    }
}
