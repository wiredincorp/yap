using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class SoundCheckFlowTests
{
    private static SoundCheckState At(string phase, double position = 0, float? peakDb = -12, string? output = null, string? error = null) =>
        new(phase, 10, position, peakDb, output, error);

    [Fact]
    public void It_is_offered_by_engines_that_can_run_it()
    {
        Assert.True(SoundCheckFlow.Supported(["chain.v1", SoundCheckFlow.Capability]));
        Assert.False(SoundCheckFlow.Supported(["chain.v1"]));
        Assert.False(SoundCheckFlow.Supported(null));
        Assert.Equal(10, SoundCheckFlow.Seconds);
    }

    [Fact]
    public void Before_a_check_it_says_what_it_does_or_what_it_needs()
    {
        Assert.Equal("Start audio to run a sound check.", SoundCheckFlow.Describe(null, audioRunning: false));
        Assert.StartsWith("Record 10 seconds with your effects", SoundCheckFlow.Describe(null, audioRunning: true));
        Assert.StartsWith("Record 10 seconds", SoundCheckFlow.Describe(At("idle"), audioRunning: true));
        Assert.Equal("Record and listen", SoundCheckFlow.ButtonLabel(null));
        Assert.False(SoundCheckFlow.IsActive(At("idle")));
    }

    [Fact]
    public void Recording_counts_down_and_the_button_stops_it()
    {
        var recording = At("recording", position: 3.2);
        Assert.True(SoundCheckFlow.IsActive(recording));
        Assert.Equal("Recording: talk as you normally would. 7 s left.", SoundCheckFlow.Describe(recording, true));
        Assert.Equal("Stop", SoundCheckFlow.ButtonLabel(recording));
        Assert.Equal(0.32, SoundCheckFlow.Progress(recording), 3);
        Assert.Contains("1 s left", SoundCheckFlow.Describe(At("recording", position: 9.99), true));
    }

    [Fact]
    public void Playback_names_the_device_it_plays_on()
    {
        Assert.True(SoundCheckFlow.IsActive(At("waiting")));
        Assert.Equal("Getting the playback ready…", SoundCheckFlow.Describe(At("waiting"), true));
        Assert.Equal("Playing back on Headphones (EVO8). This is your processed microphone.",
            SoundCheckFlow.Describe(At("playing", 5, output: "Headphones (EVO8)"), true));
        Assert.Equal("Playing back. This is your processed microphone.", SoundCheckFlow.Describe(At("playing", 5), true));
        Assert.Equal(1, SoundCheckFlow.Progress(At("playing", 12)));
        Assert.Equal(0, SoundCheckFlow.Progress(new SoundCheckState("playing", 0, 1, null, null, null)));
    }

    [Fact]
    public void A_finished_check_comments_on_the_level_only_when_it_is_off()
    {
        Assert.Equal("Done. Run it again after changing your effects to compare.", SoundCheckFlow.Describe(At("done", 10, peakDb: -9), true));
        Assert.Contains("peaked at -31 dB, which is quiet", SoundCheckFlow.Describe(At("done", 10, peakDb: -31.2f), true));
        Assert.Contains("full scale", SoundCheckFlow.Describe(At("done", 10, peakDb: 0), true));
        Assert.Contains("heard nothing", SoundCheckFlow.Describe(At("done", 10, peakDb: null), true));
        Assert.Equal("Check again", SoundCheckFlow.ButtonLabel(At("done", 10)));
        Assert.False(SoundCheckFlow.IsActive(At("done", 10)));
    }

    [Fact]
    public void A_check_that_stopped_early_says_why()
    {
        var stopped = At("stopped", error: "There is no device to play the recording on.");
        Assert.Equal("There is no device to play the recording on.", SoundCheckFlow.Describe(stopped, true));
        Assert.Equal("Stopped.", SoundCheckFlow.Describe(At("stopped"), true));
        Assert.Equal("Check again", SoundCheckFlow.ButtonLabel(stopped));
    }
}
