using System.Text.Json;
using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class QuietOutputTests
{
    private static AudioDevice Output(string id, string name, bool isDefault = false, bool communications = false) =>
        new(id, name, DataFlow.Render, isDefault, communications, null, null);

    private static readonly AudioDevice[] Devices =
    [
        Output("speakers", "Speakers (EVO8)", isDefault: true),
        Output("headset", "Headset", communications: true),
        Output("cable", "CABLE Input (VB-Audio Virtual Cable)"),
        Output("cable-b", "CABLE-B Input (VB-Audio Cable B)"),
        Output("hdmi", "LG Monitor (HDMI)"),
        Output("phones", "Headphones (EVO8 3-4)"),
        new("mic", "Microphone", DataFlow.Capture, true, true, null, null),
    ];

    private static AudioState State(string? output = "cable", string? monitor = "phones") =>
        new(AudioStatus.Running, null,
            new AudioSettings(true, "mic", output, null, 0, false, true, MonitorEnabled: monitor is not null, MonitorDeviceId: monitor),
            null);

    private static AppOutputState Setting(bool enabled = true, string? device = "cable-b", string? name = "CABLE-B Input",
        bool available = true, string? problem = null, string? error = null, params string[] moved) =>
        new(enabled, device, name, available, problem, error, moved);

    private static AppAudioInfo App(bool enabled = true, bool capturing = true, bool off = false, bool moved = false, string? outputError = null) =>
        new("spotify.exe", "Spotify", true, true, enabled, 1, capturing, null, 0, null, null, off, moved, outputError);

    [Fact]
    public void HeardOutputsAndTheMicsCableAreNotOffered()
    {
        var choices = QuietOutput.Choices(Devices, State(), Setting());
        // Not the Windows defaults, yap's cable, the monitor, or a recording device.
        Assert.Equal(["cable-b", "hdmi"], choices.Select(c => c.Id));
        // Virtual cables first: the likeliest outputs nobody hears.
        Assert.Equal("CABLE-B Input (VB-Audio Cable B)", choices[0].Name);
    }

    [Fact]
    public void AnOutputOfTheUsersMixesIsNotOffered()
    {
        var mix = new UserMixInfo("mix-1", "Recording", false, 1, new Dictionary<string, float>(),
            [new MixOutputInfo("CABLE-B", "CABLE-B Input", true)]);
        var choices = QuietOutput.Choices(Devices, State(), Setting(device: null), [mix]);
        Assert.Equal(["hdmi"], choices.Select(c => c.Id));
    }

    [Fact]
    public void AChosenDeviceThatIsGoneOrHeardStaysListed()
    {
        var gone = QuietOutput.Choices(Devices, State(), Setting(device: "usb", name: "USB Speaker"));
        Assert.Equal(new QuietChoice("usb", "USB Speaker (not connected)"), gone[^1]);
        var heard = QuietOutput.Choices(Devices, State(), Setting(device: "speakers", name: "Speakers"));
        Assert.Equal(new QuietChoice("speakers", "Speakers (EVO8) (heard)"), heard[^1]);
        // With no audio state yet, only the defaults are left out.
        Assert.Equal(4, QuietOutput.Choices(Devices, null, null).Count);
    }

    [Fact]
    public void TheSummarySaysWhatIsWrongOrWhatItDoes()
    {
        Assert.Equal(string.Empty, QuietOutput.Summary(Setting(enabled: false)));
        Assert.Contains("Mark an app", QuietOutput.Summary(Setting()));
        Assert.Equal("1 app is off your speakers.", QuietOutput.Summary(Setting(moved: "spotify.exe")));
        Assert.Equal("2 apps are off your speakers.", QuietOutput.Summary(Setting(moved: ["a.exe", "b.exe"])));
        Assert.Equal("Choose an output you don't listen to.", QuietOutput.Summary(Setting(device: null, problem: "Choose an output you don't listen to.")));
        // A Windows update broke it: say so, and how to put apps back by hand.
        var broken = QuietOutput.Summary(Setting(available: false, error: "the call into Windows stopped unexpectedly"));
        Assert.Contains("stopped unexpectedly", broken);
        Assert.Contains(QuietOutput.ResetHint, broken);
    }

    [Fact]
    public void TheExplanationSaysWhatItTrades()
    {
        Assert.Contains("isn't documented", QuietOutput.Explanation);
        Assert.Contains("Windows update", QuietOutput.Explanation);
        Assert.Contains("puts it back", QuietOutput.Explanation);
    }

    [Fact]
    public void RowsSayWhereTheAppPlays()
    {
        var on = Setting();
        Assert.Equal("In your mic", QuietOutput.Status(App(), on));
        Assert.Equal("In your mic · off your speakers", QuietOutput.Status(App(off: true, moved: true), on));
        Assert.Equal("In your mic · still on your speakers: refused", QuietOutput.Status(App(off: true, outputError: "refused"), on));
        // With the setting off, a marked app's old error isn't news.
        Assert.Equal("In your mic", QuietOutput.Status(App(off: true, outputError: "refused"), Setting(enabled: false)));
        Assert.Equal("Waiting for audio to start", QuietOutput.Status(App(capturing: false), on));
        Assert.Equal("Playing", QuietOutput.Status(App(enabled: false, capturing: false), on));
        Assert.True(QuietOutput.ShowsButton(App(), on));
        Assert.False(QuietOutput.ShowsButton(App(enabled: false), on));
        Assert.False(QuietOutput.ShowsButton(App(), Setting(enabled: false)));
        Assert.False(QuietOutput.ShowsButton(App(), null));
    }

    [Fact]
    public void TheEngineAnswerReadsWithAndWithoutTheSetting()
    {
        var options = new JsonSerializerOptions(JsonSerializerDefaults.Web);
        var old = JsonSerializer.Deserialize<AppAudioList>(
            """{"apps":[{"exe":"a.exe","name":"A","running":true,"active":true,"enabled":true,"gain":1,"capturing":true,"error":null,"level":0}]}""", options)!;
        Assert.Null(old.Output);
        Assert.False(old.Apps[0].OffSpeakers);
        var now = JsonSerializer.Deserialize<AppAudioList>(
            """{"apps":[{"exe":"a.exe","name":"A","running":true,"active":true,"enabled":true,"gain":1,"capturing":true,"error":null,"level":0,"offSpeakers":true,"speakersOff":true,"outputError":null}],"output":{"enabled":true,"deviceId":"q","deviceName":"Q","available":true,"problem":null,"error":null,"moved":["a.exe"]}}""", options)!;
        Assert.True(now.Apps[0].SpeakersOff);
        Assert.Equal(["a.exe"], now.Output!.Moved);
    }
}
