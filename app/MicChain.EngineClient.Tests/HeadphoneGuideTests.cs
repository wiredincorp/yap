using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class HeadphoneGuideTests
{
    private const string MicCable = "mic-cable", ListenCable = "listen-cable", Phones = "phones";

    private static AudioDevice Render(string id, string name, bool isDefault = false) =>
        new(id, name, DataFlow.Render, isDefault, isDefault, null, null);

    private static DeviceList Devices(string windowsOutput = Phones) => new([
        Render(MicCable, "CABLE Input (VB-Audio Virtual Cable)", windowsOutput == MicCable),
        Render(ListenCable, "CABLE-A Input (VB-Audio Cable A)", windowsOutput == ListenCable),
        Render(Phones, "Headphones (Focusrite USB)", windowsOutput == Phones),
    ]);

    private static HeadphoneSettings Settings(bool enabled = true, string? source = ListenCable, string? output = Phones) =>
        new(enabled, source, output, null, null, 0, new ChainConfig(false, []), RouteWindowsOutput: true);

    private static HeadphoneState Running => new(AudioStatus.Running, null, null);

    [Fact]
    public void BeforeSetUpItExplainsTheCableAndOffersSetUp()
    {
        var guide = HeadphoneGuide.Evaluate(true, Settings(false, null, null), null, Devices());

        Assert.Equal(HeadphoneStage.NotSetUp, guide.Stage);
        Assert.Equal(HeadphoneAction.SetUp, guide.Action);
        Assert.Contains("spare virtual cable", guide.Message);
        Assert.Null(guide.Route);
    }

    [Fact]
    public void WithNoCableInstalledItSaysSo()
    {
        var guide = HeadphoneGuide.Evaluate(true, Settings(false, null, null), null, new([Render(Phones, "Headphones (Focusrite USB)", true)]));

        Assert.Contains("isn't installed", guide.Message);
    }

    [Fact]
    public void RunningWithWindowsOnTheSourceMeansEverythingIsHeardThroughTheChain()
    {
        var guide = HeadphoneGuide.Evaluate(true, Settings(), Running, Devices(windowsOutput: ListenCable));

        Assert.Equal(HeadphoneTone.Good, guide.Tone);
        Assert.Equal(HeadphoneAction.None, guide.Action);
        Assert.Contains("monitor too", guide.Message);
        Assert.Equal("CABLE-A Input (VB-Audio Cable A) → Headphones (Focusrite USB)", guide.Route);
    }

    [Fact]
    public void RunningWhileWindowsPlaysElsewhereOffersToSendAllSoundThrough()
    {
        var guide = HeadphoneGuide.Evaluate(true, Settings(), Running, Devices(windowsOutput: Phones));

        Assert.Equal(HeadphoneTone.Caution, guide.Tone);
        Assert.Equal(HeadphoneAction.RouteWindows, guide.Action);
        Assert.Contains("Windows plays to Headphones (Focusrite USB)", guide.Message);
    }

    [Fact]
    public void OffWhileWindowsStillPlaysIntoTheCableWarnsOfSilenceAndOffersTheHeadphones()
    {
        var guide = HeadphoneGuide.Evaluate(true, Settings(enabled: false), null, Devices(windowsOutput: ListenCable));

        Assert.Equal(HeadphoneStage.Off, guide.Stage);
        Assert.Equal(HeadphoneAction.PlayOnHeadphones, guide.Action);
        Assert.Equal("Play on Headphones (Focusrite USB)", guide.ActionLabel);
    }

    [Fact]
    public void OffIsQuietWhenWindowsPlaysOnTheHeadphones()
    {
        var guide = HeadphoneGuide.Evaluate(true, Settings(enabled: false), null, Devices());

        Assert.Equal(HeadphoneAction.None, guide.Action);
        Assert.StartsWith("Off.", guide.Message);
    }

    [Fact]
    public void AMissingDeviceSaysWhatToDo()
    {
        var state = new HeadphoneState(AudioStatus.Recovering, "'Headphones (Focusrite USB)' is not connected", null);

        var guide = HeadphoneGuide.Evaluate(true, Settings(), state, Devices());

        Assert.Equal(HeadphoneStage.Failed, guide.Stage);
        Assert.Contains("Plug it in, or choose another device.", guide.Message);
        Assert.Equal(HeadphoneAction.SetUp, guide.Action);
    }

    [Fact]
    public void AStoppedEngineOrAnOldOneSaysWhatToDo()
    {
        Assert.Contains("Reconnect", HeadphoneGuide.Evaluate(false, null, null, Devices()).Message);
        Assert.Contains("Quit yap", HeadphoneGuide.Evaluate(true, null, null, Devices()).Message);
    }

    [Fact]
    public void SetUpSuggestsASpareCableAndTheHeadphones()
    {
        var settings = Settings(false, null, null);

        Assert.Equal(ListenCable, HeadphoneGuide.SuggestSource(settings, Devices(), MicCable));
        Assert.Equal(Phones, HeadphoneGuide.SuggestHeadphones(settings, Devices()));
        // The Windows output is a cable: no headphones to suggest.
        Assert.Null(HeadphoneGuide.SuggestHeadphones(settings, Devices(windowsOutput: MicCable)));
    }

    [Fact]
    public void TheFormRefusesPairsThatCannotWork()
    {
        Assert.NotNull(HeadphoneGuide.Problem(null, Phones, null));
        Assert.Contains("loop", HeadphoneGuide.Problem(Phones, Phones, null));
        Assert.Contains("Your mic plays to that cable", HeadphoneGuide.Problem(MicCable, Phones, MicCable));
        Assert.Null(HeadphoneGuide.Problem(ListenCable, Phones, MicCable));
    }
}
