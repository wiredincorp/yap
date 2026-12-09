using System.Text.Json;
using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class InputChannelChoicesTests
{
    private static AudioSettings Settings(InputChannels mode, int? channel = null) =>
        new(true, "evo8", null, channel, 0, false, true, InputChannels: mode);

    [Fact]
    public void ATwoInputInterfaceOffersEachInputBothMixedAndStereoInPlainWords()
    {
        var labels = InputChannelChoices.For(2).Select(c => c.Label);

        Assert.Equal(["Mono · Input 1", "Mono · Input 2", "Mono · Both mixed", "Stereo"], labels);
    }

    [Fact]
    public void AOneChannelInputHasNothingElseToChoose()
    {
        var choices = InputChannelChoices.For(1);

        Assert.Equal(["Mono · Input 1"], choices.Select(c => c.Label));
    }

    [Fact]
    public void AWiderInputOffersEveryInputAndSaysWhichPairTheOthersUse()
    {
        var labels = InputChannelChoices.For(4).Select(c => c.Label).ToList();

        Assert.Equal("Mono · Input 4", labels[3]);
        Assert.Equal("Mono · Inputs 1 + 2 mixed", labels[4]);
        Assert.Equal("Stereo · Inputs 1 + 2", labels[5]);
    }

    [Fact]
    public void ASavedInputTheDeviceDoesNotShowStaysListedAndSelected()
    {
        var settings = Settings(InputChannels.Mono, 5);
        var choices = InputChannelChoices.For(2, settings);

        Assert.Equal("Mono · Input 6", choices[InputChannelChoices.IndexOf(choices, settings)].Label);
    }

    [Theory]
    [InlineData(InputChannels.Mono, null, "Mono · Input 1")]
    [InlineData(InputChannels.Mono, 0, "Mono · Input 1")]
    [InlineData(InputChannels.Mono, 1, "Mono · Input 2")]
    [InlineData(InputChannels.Mix, 1, "Mono · Both mixed")]
    [InlineData(InputChannels.Stereo, null, "Stereo")]
    public void TheCurrentSettingIsTheCheckedChoice(InputChannels mode, int? channel, string expected)
    {
        var choices = InputChannelChoices.For(2);

        Assert.Equal(expected, choices[InputChannelChoices.IndexOf(choices, Settings(mode, channel))].Label);
    }

    [Fact]
    public void SwitchingSendsTheModeAndKeepsTheSavedInputForGoingBackToMono()
    {
        var settings = Settings(InputChannels.Mono, 1) with { GainDb = -3, Muted = true, MonitorEnabled = true, MonitorDeviceId = "phones" };
        var choices = InputChannelChoices.For(2);

        var mixed = InputChannelChoices.Configuration(settings, choices[2]);
        Assert.Equal(InputChannels.Mix, mixed.InputChannels);
        Assert.Equal(1, mixed.CaptureChannel);
        Assert.Equal(-3, mixed.GainDb);
        Assert.True(mixed.Muted);
        Assert.Equal("phones", mixed.MonitorDeviceId);
        // Only the input channels change: no engine option is sent.
        Assert.Null(mixed.Asio);
        Assert.Null(mixed.EnginePreset);

        var first = InputChannelChoices.Configuration(settings, choices[0]);
        Assert.Equal(InputChannels.Mono, first.InputChannels);
        Assert.Equal(0, first.CaptureChannel);
    }

    [Fact]
    public void TheChannelCountComesFromTheStreamThenTheChosenOrDefaultDevice()
    {
        static AudioDevice Input(string id, int channels, bool isDefault) =>
            new(id, id, DataFlow.Capture, isDefault, false, new(48000, channels, 32, true), null);
        AudioDevice[] devices = [Input("mono-mic", 1, false), Input("evo8", 2, true)];
        var stopped = new AudioState(AudioStatus.Stopped, null, Settings(InputChannels.Mono) with { CaptureDeviceId = "mono-mic" }, null);

        Assert.Equal(1, InputChannelChoices.Channels(stopped, devices));
        Assert.Equal(2, InputChannelChoices.Channels(stopped with { Settings = stopped.Settings with { CaptureDeviceId = null } }, devices));
        Assert.Null(InputChannelChoices.Channels(stopped with { Settings = stopped.Settings with { CaptureDeviceId = "gone" } }, devices));
        var stream = new StreamInfo("evo8", "Mic | Line 1/2 (Audient EVO8)", 48000, 2, 128, 256, 3, true);
        var running = stopped with { Status = AudioStatus.Running, Streams = new(stream, stream, 48000, 256) };
        Assert.Equal(2, InputChannelChoices.Channels(running, devices));
    }

    [Fact]
    public void InputChannelsTravelInTheEnginesSpellingAndOnlyWhenSet()
    {
        var configuration = new AudioConfiguration(null, null, 1, 0, true, true, InputChannels: InputChannels.Mix);
        var sent = JsonSerializer.Serialize(configuration, EngineJsonContext.Default.AudioConfiguration);
        Assert.Contains("\"inputChannels\":\"mix\"", sent);
        Assert.Contains("\"captureChannel\":1", sent);
        var older = JsonSerializer.Serialize(configuration with { InputChannels = null }, EngineJsonContext.Default.AudioConfiguration);
        Assert.DoesNotContain("inputChannels", older);

        var state = JsonSerializer.Deserialize("""
            {"status":"stopped","error":null,"settings":{"enabled":false,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"inputChannels":"stereo","gainDb":0,"muted":true,"lowLatency":true},"streams":null}
            """, EngineJsonContext.Default.AudioState)!;
        Assert.Equal(InputChannels.Stereo, state.Settings.InputChannels);
    }
}
