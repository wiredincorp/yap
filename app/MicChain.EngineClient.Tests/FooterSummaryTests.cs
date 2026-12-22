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

    [Theory]
    [InlineData("Line 1/2 (2- Audient EVO8)", "Audient EVO8", "Line 1/2")]
    [InlineData("Microphone (Steam Streaming Microphone)", "Steam Streaming Microphone", "Microphone")]
    [InlineData("Microphone (Realtek(R) Audio)", "Realtek(R) Audio", "Microphone")]
    [InlineData("Yeti Stereo Microphone", "Yeti Stereo Microphone", null)]
    [InlineData("Windows default", "Windows default", null)]
    [InlineData("(Odd)", "(Odd)", null)]
    public void Endpoint_names_split_into_the_device_and_the_endpoint_on_it(string name, string device, string? endpoint)
    {
        Assert.Equal((device, endpoint), FooterSummary.SplitName(name));
    }

    [Fact]
    public void The_mic_pill_names_the_device_over_the_endpoint_and_the_channels_in_use()
    {
        var line = FooterSummary.Microphone(true, "Line 1/2 (2- Audient EVO8)", new(InputChannels.Mono, 0, "Mono · Input 1"));
        Assert.Equal(("Audient EVO8", "Line 1/2 · Input 1"), (line.Title, line.Details));

        Assert.Equal("Line 1/2 · Inputs mixed", FooterSummary.Microphone(true, "Line 1/2 (Audient EVO8)", new(InputChannels.Mix, 0, "Mono · Both mixed")).Details);
        Assert.Equal("Stereo", FooterSummary.Microphone(true, "Yeti", new(InputChannels.Stereo, 0, "Stereo")).Details);
        // One channel: nothing to choose, so the endpoint alone, or what it is.
        Assert.Equal("Microphone", FooterSummary.Microphone(true, "Yeti", null).Details);
        Assert.Equal("Engine disconnected", FooterSummary.Microphone(false, "Line 1/2 (Audient EVO8)", null).Details);
    }

    [Fact]
    public void The_virtual_mic_pill_names_the_cable_and_says_whether_other_apps_hear_yap()
    {
        var on = FooterSummary.VirtualMic(true, Routed(working: true));
        Assert.Equal(("Steam Streaming Microphone", "Virtual mic on", FooterTone.Good), (on.Title, on.Details, on.Tone));

        var check = FooterSummary.VirtualMic(true, Routed(working: false));
        Assert.Equal(("Steam Streaming Microphone", "Check virtual mic", FooterTone.Caution), (check.Title, check.Details, check.Tone));

        var off = FooterSummary.VirtualMic(true, new CableStatus(CableStage.Ready, Steam, "", []));
        Assert.Equal(("Steam Streaming Microphone", "Virtual mic off", FooterTone.Off), (off.Title, off.Details, off.Tone));

        Assert.Equal(("Virtual mic", "Not set up"), Lines(FooterSummary.VirtualMic(true, new CableStatus(CableStage.NoCable, null, "", []))));
        Assert.Equal(("Virtual mic", "Looking for cables…"), Lines(FooterSummary.VirtualMic(true, null)));
        var disconnected = FooterSummary.VirtualMic(false, Routed(working: true));
        Assert.Equal(("Engine disconnected", FooterTone.Off), (disconnected.Details, disconnected.Tone));

        static (string, string) Lines(FooterLine line) => (line.Title, line.Details);
    }

    [Fact]
    public void The_output_pill_names_where_you_hear_yap_over_the_delay_and_rate()
    {
        var line = FooterSummary.Output(true, "Loop-back 1/2 (Audient EVO8)", null, AudioStatus.Running, 96000, 14);
        Assert.Equal(("Loop-back 1/2", "14 ms · 96 kHz", FooterTone.Good), (line.Title, line.Details, line.Tone));

        Assert.Equal("88.2 kHz", FooterSummary.Output(true, "Speakers", null, AudioStatus.Running, 88200, null).Details);
        Assert.Equal("Monitor off · 14 ms · 96 kHz", FooterSummary.Output(true, "Speakers", "Monitor off", AudioStatus.Running, 96000, 14).Details);
        Assert.Equal("Reconnecting…", FooterSummary.Output(true, "Speakers", null, AudioStatus.Recovering, null, null).Details);
        Assert.Equal("Audio stopped", FooterSummary.Output(true, "Windows default", null, AudioStatus.Stopped, null, null).Details);
        var disconnected = FooterSummary.Output(false, "Speakers", "Monitor off", AudioStatus.Stopped, null, null);
        Assert.Equal(("Engine disconnected", FooterTone.Off), (disconnected.Details, disconnected.Tone));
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
        Assert.Equal(("Set up headphones", "Spare cable needed"), (setUp.Title, setUp.Details));
    }

    [Fact]
    public void The_mic_pill_bundles_virtual_mic_status_and_tone()
    {
        var on = FooterSummary.Microphone(true, "Line 1/2 (2- Audient EVO8)", new(InputChannels.Mono, 0, "Mono · Input 1"), Routed(working: true));
        Assert.Equal(("Audient EVO8", "Virtual mic on · Input 1", FooterTone.Good), (on.Title, on.Details, on.Tone));

        var onNoChannels = FooterSummary.Microphone(true, "Line 1/2 (2- Audient EVO8)", null, Routed(working: true));
        Assert.Equal(("Audient EVO8", "Virtual mic on · Line 1/2", FooterTone.Good), (onNoChannels.Title, onNoChannels.Details, onNoChannels.Tone));

        var attention = FooterSummary.Microphone(true, "Line 1/2 (2- Audient EVO8)", new(InputChannels.Mono, 0, "Mono · Input 1"), Routed(working: false));
        Assert.Equal(("Audient EVO8", "Check virtual mic", FooterTone.Caution), (attention.Title, attention.Details, attention.Tone));

        var off = FooterSummary.Microphone(true, "Line 1/2 (2- Audient EVO8)", new(InputChannels.Mono, 0, "Mono · Input 1"), new CableStatus(CableStage.Ready, Steam, "", []));
        Assert.Equal(("Audient EVO8", "Line 1/2 · Input 1", FooterTone.Off), (off.Title, off.Details, off.Tone));

        var noCable = FooterSummary.Microphone(true, "Yeti", null, new CableStatus(CableStage.NoCable, null, "", []));
        Assert.Equal(("Yeti", "No virtual mic", FooterTone.Off), (noCable.Title, noCable.Details, noCable.Tone));

        var disconnected = FooterSummary.Microphone(false, "Line 1/2 (2- Audient EVO8)", null, Routed(working: true));
        Assert.Equal(("Audient EVO8", "Engine disconnected", FooterTone.Off), (disconnected.Title, disconnected.Details, disconnected.Tone));
    }

    [Fact]
    public void The_listening_pill_shows_monitor_state_level_and_direct_output()
    {
        var monitoring = FooterSummary.Listening(true, "Main Output 1/2 (Audient EVO8)", monitoring: true, cableOutput: true, monitorLevel: 0.75f);
        Assert.Equal(("Main Output 1/2", "Monitor on · 75%", FooterTone.Good), (monitoring.Title, monitoring.Details, monitoring.Tone));

        var monitoringNoMix = FooterSummary.Listening(true, "Main Output 1/2 (Audient EVO8)", monitoring: true, cableOutput: true, monitorLevel: null);
        Assert.Equal(("Main Output 1/2", "Monitor on", FooterTone.Good), (monitoringNoMix.Title, monitoringNoMix.Details, monitoringNoMix.Tone));

        var monitorOff = FooterSummary.Listening(true, "Main Output 1/2 (Audient EVO8)", monitoring: false, cableOutput: true, monitorLevel: 1f);
        Assert.Equal(("Main Output 1/2", "Monitor off", FooterTone.Off), (monitorOff.Title, monitorOff.Details, monitorOff.Tone));

        var direct = FooterSummary.Listening(true, "Speakers (Realtek Audio)", monitoring: false, cableOutput: false, monitorLevel: 1f);
        Assert.Equal(("Speakers", "Direct output", FooterTone.Off), (direct.Title, direct.Details, direct.Tone));

        var disconnected = FooterSummary.Listening(false, "Speakers", monitoring: true, cableOutput: true, monitorLevel: 0.5f);
        Assert.Equal(("Speakers", "Engine disconnected", FooterTone.Off), (disconnected.Title, disconnected.Details, disconnected.Tone));
    }

    [Fact]
    public void The_latency_indicator_stays_plain_and_concise()
    {
        Assert.Equal(("14 ms", "Latency", FooterTone.Good), Tuple(FooterSummary.Latency(true, AudioStatus.Running, 48000, 14)));
        Assert.Equal(("48 kHz", "Latency", FooterTone.Good), Tuple(FooterSummary.Latency(true, AudioStatus.Running, 48000, null)));
        Assert.Equal(("Reconnecting", "Latency", FooterTone.Caution), Tuple(FooterSummary.Latency(true, AudioStatus.Recovering, null, null)));
        Assert.Equal(("Idle", "Latency", FooterTone.Off), Tuple(FooterSummary.Latency(true, AudioStatus.Stopped, null, null)));
        Assert.Equal(("Offline", "Latency", FooterTone.Off), Tuple(FooterSummary.Latency(false, AudioStatus.Running, 48000, 14)));

        static (string, string, FooterTone) Tuple(FooterLine line) => (line.Title, line.Details, line.Tone);
    }
}
