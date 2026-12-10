using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class FooterSummaryTests
{
    private static readonly Cable Steam = new("Steam Streaming Microphone",
        new("steam-playback", "Speakers (Steam Streaming Microphone)", true, true, 48000, 2),
        new("steam-recording", "Microphone (Steam Streaming Microphone)", false, true, 48000, 2), true);

    private static CableStatus Routed(bool working) =>
        new(CableStage.Routed, Steam, "", [new(working, "check")]);

    [Fact]
    public void While_yap_feeds_a_cable_the_output_button_names_the_cable_and_says_the_virtual_mic_is_on()
    {
        var line = FooterSummary.Output(true, Routed(working: true), "Speakers (Steam Streaming Microphone)", AudioStatus.Running, 88200, 25);

        Assert.Equal("Steam Streaming Microphone", line.Title);
        Assert.Equal("Virtual mic on · 88.2 kHz · 25 ms", line.Details);
        Assert.Equal(FooterTone.Good, line.Tone);
    }

    [Fact]
    public void A_cable_that_needs_attention_is_still_where_the_sound_goes()
    {
        var line = FooterSummary.Output(true, Routed(working: false), "Speakers (Steam Streaming Microphone)", AudioStatus.Stopped, null, null);

        Assert.Equal("Steam Streaming Microphone", line.Title);
        Assert.Equal("Check virtual mic · Audio stopped", line.Details);
        Assert.Equal(FooterTone.Caution, line.Tone);
    }

    [Fact]
    public void Without_a_cable_the_output_button_names_the_device()
    {
        var ready = new CableStatus(CableStage.Ready, Steam, "", []);
        var line = FooterSummary.Output(true, ready, "Main Output 1/2 (Audient EVO8)", AudioStatus.Running, 48000, null);

        Assert.Equal("Main Output 1/2 (Audient EVO8)", line.Title);
        Assert.Equal("Virtual mic off · 48 kHz", line.Details);
        Assert.Equal(FooterTone.Off, line.Tone);
        Assert.Equal("Virtual mic off · Reconnecting…", FooterSummary.Output(true, null, "Speakers", AudioStatus.Recovering, null, null).Details);
    }

    [Fact]
    public void Without_the_engine_the_output_button_says_so_and_shows_no_state()
    {
        var line = FooterSummary.Output(false, Routed(working: true), "Speakers", AudioStatus.Stopped, null, null);

        Assert.Equal("Engine disconnected", line.Details);
        Assert.Equal(FooterTone.Off, line.Tone);
    }

    [Fact]
    public void The_output_menu_offers_devices_but_not_the_cables_the_virtual_mic_offers()
    {
        (string? Id, string Name)[] choices = [(null, "Windows default"), ("steam-playback", "Speakers (Steam Streaming Microphone)"), ("evo8", "Main Output 1/2 (Audient EVO8)")];

        var playback = FooterSummary.Playback(choices, c => c.Id, [Steam]);

        Assert.Equal(["Windows default", "Main Output 1/2 (Audient EVO8)"], playback.Select(c => c.Name));
    }

    private static HeadphoneGuidance Guidance(HeadphoneStage stage, HeadphoneTone tone, string? route = "Loop-back 1/2 → Main Output 1/2") =>
        new(stage, tone, "message") { Route = route };

    [Fact]
    public void The_headphone_button_says_whether_headphone_EQ_is_on_and_where_it_plays()
    {
        var on = FooterSummary.Headphones(Guidance(HeadphoneStage.Running, HeadphoneTone.Good));
        Assert.Equal(("Headphone EQ on", "Loop-back 1/2 → Main Output 1/2", FooterTone.Good), (on.Title, on.Details, on.Tone));

        var broken = FooterSummary.Headphones(Guidance(HeadphoneStage.Failed, HeadphoneTone.Problem));
        Assert.Equal(("Headphone EQ not working", FooterTone.Problem), (broken.Title, broken.Tone));

        Assert.Equal("Headphone EQ off", FooterSummary.Headphones(Guidance(HeadphoneStage.Off, HeadphoneTone.Neutral)).Title);
        Assert.Equal(FooterTone.Off, FooterSummary.Headphones(Guidance(HeadphoneStage.Off, HeadphoneTone.Neutral)).Tone);
        var setUp = FooterSummary.Headphones(Guidance(HeadphoneStage.NotSetUp, HeadphoneTone.Neutral, route: null));
        Assert.Equal(("Set up headphone EQ", "Needs a spare virtual cable"), (setUp.Title, setUp.Details));
    }
}
