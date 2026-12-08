using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class CableRoutingTests
{
    private static Cable Pair(string id) => new("Cable",
        new(id, "Speakers", true, false, 48000, 2),
        new(id + "-mic", "Microphone", false, false, 48000, 2), false);

    [Fact]
    public async Task PartialEnableRestoresDefaultsBeforeReportingFailure()
    {
        var cable = Pair("cable");
        var windows = new PartialEnableEndpoints();
        var engine = new FakeEngine("speakers");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        var change = await routing.UseAsync(cable);

        Assert.Equal(CableChange.Failed("Could not enable recording."), change);
        Assert.Empty(engine.Commands);
        Assert.Equal("speakers", windows.DefaultPlayback);
        Assert.False(routing.Busy);
    }

    [Fact]
    public void SwitchingCablesKeepsMonitoringOnThePreviousPhysicalOutput()
    {
        var first = Pair("first");
        var second = Pair("second");
        var settings = new AudioSettings(true, "input", first.Playback.Id, null, 0, false, false,
            MonitorEnabled: true, MonitorDeviceId: first.Playback.Id);

        var configuration = CableRouting.CableConfiguration(settings, second, [first, second], "headphones");

        Assert.Equal(second.Playback.Id, configuration.RenderDeviceId);
        Assert.Equal("headphones", configuration.MonitorDeviceId);
        Assert.True(configuration.MonitorEnabled);
    }

    [Fact]
    public async Task AcceptedRouteWithFailedStartIsPartialAndRemembersThePriorOutput()
    {
        var (routing, engine) = await RouteAsync("headphones", running: false);
        engine.StartError = "failed to open 'USB Mic': device not found";

        var change = await routing.UseAsync(routing.Cables[0]);

        Assert.Equal(CableChange.Partial("failed to open 'USB Mic': device not found"), change);
        Assert.Equal(["configure", "start"], engine.Commands);
        Assert.Equal(routing.Cables[0].Playback.Id, engine.Output);
        Assert.Equal("headphones", engine.OutputBeforeCable);
        Assert.Equal("headphones", routing.OutputAfterCable);
        Assert.False(routing.Busy);
    }

    [Fact]
    public async Task ConnectionLostAfterTheEngineTookTheCableIsPartialNotFailed()
    {
        var (routing, engine) = await RouteAsync("headphones", running: false);
        engine.StartThrows = true;

        var change = await routing.UseAsync(routing.Cables[0]);

        Assert.Equal(CableChange.Partial("Cable selected, but yap could not start audio. Try again."), change);
        Assert.Equal("headphones", engine.OutputBeforeCable);
    }

    [Fact]
    public async Task RefusedCableIsFailedAndRemembersNothing()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        engine.RefuseOutput = true;

        var change = await routing.UseAsync(routing.Cables[0]);

        Assert.Equal(CableChange.Failed("yap could not select the cable. Try again."), change);
        Assert.Equal(["configure"], engine.Commands);
        Assert.Null(engine.OutputBeforeCable);
    }

    [Fact]
    public async Task SwitchingCablesKeepsThePhysicalOutputToRestore()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        var first = routing.Cables[0];
        var second = routing.Cables[1];
        Assert.Equal(CableChange.Done, await routing.UseAsync(first));
        engine.Commands.Clear();

        var change = await routing.UseAsync(second);

        Assert.Equal(CableChange.Done, change);
        Assert.Equal(["configure"], engine.Commands);
        Assert.Equal(second.Playback.Id, engine.Output);
        Assert.Equal("headphones", engine.Settings.MonitorDeviceId);
        Assert.Equal("headphones", engine.OutputBeforeCable);
        Assert.Equal("headphones", routing.OutputAfterCable);
    }

    [Fact]
    public async Task ChoosingTheCableInUseChangesNothing()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        engine.Commands.Clear();

        Assert.Equal(new CableChange(CableOutcome.AlreadyInUse), await routing.UseAsync(routing.Cables[0]));
        Assert.Empty(engine.Commands);
    }

    [Fact]
    public async Task StoppingSendsToThePriorOutput()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));

        var change = await routing.StopAsync();

        Assert.Equal(CableChange.Done, change);
        Assert.Equal("headphones", engine.Output);
        Assert.False(engine.Settings.Muted);
    }

    [Fact]
    public async Task StoppingWhenThePriorOutputCannotPlayIsPartial()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        engine.ConfigureError = "failed to open 'Headphones': device not found";

        var change = await routing.StopAsync();

        Assert.Equal(CableChange.Partial(
            "yap no longer sends to VB-Audio Cable A, but sound cannot play on the previous output: failed to open 'Headphones': device not found"), change);
        Assert.Equal("headphones", engine.Output);
    }

    [Fact]
    public async Task StoppingThatTheEngineRefusesIsFailed()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        engine.RefuseOutput = true;

        var change = await routing.StopAsync();

        Assert.Equal(CableChange.Failed("yap could not apply the change. Try again."), change);
        Assert.Equal(routing.Cables[0].Playback.Id, engine.Output);
    }

    [Fact]
    public async Task StoppingWithoutAPhysicalOutputToRestoreFollowsWindowsDefault()
    {
        var (routing, engine) = await RouteAsync(null, running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        Assert.Null(routing.OutputAfterCable);

        Assert.Equal(CableChange.Done, await routing.StopAsync());
        Assert.Null(engine.Output);
    }

    // --- Monitor selection when routing to a cable --------------------------

    [Theory]
    // An explicit physical monitor is kept.
    [InlineData("headphones", "speakers", "old", "headphones")]
    // No monitor: the physical output yap leaves becomes the monitor.
    [InlineData(null, "speakers", "old", "speakers")]
    // Leaving another cable: the output from before the first cable.
    [InlineData(null, "first", "old", "old")]
    [InlineData(null, "first", null, null)]
    // Windows default is what the user hears; a stale remembered output is not used.
    [InlineData(null, null, "old", null)]
    // A monitor on another cable or on the target cable is replaced.
    [InlineData("first", "speakers", "old", "speakers")]
    [InlineData("second", "speakers", "old", "speakers")]
    [InlineData("first", null, "old", null)]
    public void CableConfigurationKeepsMonitoringOnAPhysicalOutput(string? monitor, string? render, string? previous, string? expected)
    {
        var first = Pair("first");
        var second = Pair("second");
        var settings = new AudioSettings(true, "input", render, 1, 6, true, true, MonitorEnabled: true, MonitorDeviceId: monitor);

        var configuration = CableRouting.CableConfiguration(settings, second, [first, second], previous);

        Assert.Equal(expected, configuration.MonitorDeviceId);
        Assert.Equal(second.Playback.Id, configuration.RenderDeviceId);
        Assert.False(configuration.Muted);
        Assert.Equal("input", configuration.CaptureDeviceId);
        Assert.Equal(1, configuration.CaptureChannel);
        Assert.Equal(6, configuration.GainDb);
        Assert.True(configuration.LowLatency);
        // Routing to a cable must not turn the user's exclusive-mode choice off.
        Assert.Null(configuration.ExclusiveCapture);
        Assert.Null(configuration.ExclusiveRender);
        Assert.Null(configuration.Asio);
        var sent = System.Text.Json.JsonSerializer.Serialize(configuration, EngineJsonContext.Default.AudioConfiguration);
        Assert.DoesNotContain("exclusive", sent);
        // Nor the engine preset and its options.
        Assert.DoesNotContain("enginePreset", sent);
        Assert.DoesNotContain("marginMs", sent);
        Assert.DoesNotContain("cableDelay", sent);
        Assert.True(configuration.MonitorEnabled);
    }

    [Fact]
    public void EngineOptionsTravelInTheEnginesSpelling()
    {
        var configuration = new AudioConfiguration(null, null, null, 0, true, true,
            EnginePreset: EnginePreset.Custom, MarginMs: 2.5f, CableDelay: CableDelay.Measure);
        var sent = System.Text.Json.JsonSerializer.Serialize(configuration, EngineJsonContext.Default.AudioConfiguration);
        Assert.Contains("\"enginePreset\":\"custom\"", sent);
        Assert.Contains("\"marginMs\":2.5", sent);
        Assert.Contains("\"cableDelay\":\"measure\"", sent);

        var state = System.Text.Json.JsonSerializer.Deserialize("""
            {"status":"running","error":null,"settings":{"enabled":true,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"gainDb":0,"muted":false,"lowLatency":true,"enginePreset":"auto","marginMs":1,"cableDelay":"estimate"},
             "streams":null}
            """, EngineJsonContext.Default.AudioState)!;
        Assert.Equal(EnginePreset.Auto, state.Settings.EnginePreset);
        Assert.Equal(CableDelay.Estimate, state.Settings.CableDelay);
        // An engine from before presets sends none.
        var older = System.Text.Json.JsonSerializer.Deserialize("""
            {"status":"stopped","error":null,"settings":{"enabled":false,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"gainDb":0,"muted":true,"lowLatency":true},"streams":null}
            """, EngineJsonContext.Default.AudioState)!;
        Assert.Null(older.Settings.EnginePreset);
    }

    // --- Routing from a stopped or muted engine ------------------------------

    [Fact]
    public async Task UsingACableFromAStoppedEngineStartsAudioAndRemembersTheOutput()
    {
        var (routing, engine) = await RouteAsync("headphones", running: false);

        var change = await routing.UseAsync(routing.Cables[0]);

        Assert.Equal(CableChange.Done, change);
        Assert.Equal(["configure", "start"], engine.Commands);
        Assert.True(engine.Settings.Enabled);
        Assert.Equal(routing.Cables[0].Playback.Id, engine.Output);
        Assert.Equal("headphones", engine.OutputBeforeCable);
    }

    [Fact]
    public async Task UsingACableUnmutes()
    {
        var engine = new FakeEngine("headphones", running: true, muted: true);
        var routing = new CableRouting(new InstalledEndpoints(), engine, engine, CancellationToken.None);
        Assert.NotNull(await routing.RefreshAsync());

        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        Assert.False(engine.Settings.Muted);
    }

    [Fact]
    public async Task StoppingKeepsMuteAndMonitoring()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        engine.Settings = engine.Settings with { Muted = true };

        Assert.Equal(CableChange.Done, await routing.StopAsync());
        Assert.True(engine.Settings.Muted);
        Assert.True(engine.Settings.MonitorEnabled);
        Assert.Equal("headphones", engine.Settings.MonitorDeviceId);
    }

    [Fact]
    public async Task StoppingWhenTheConnectionIsLostIsFailed()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        engine.ConfigureThrows = new IOException("The engine closed the connection.");

        Assert.Equal(CableChange.Failed("yap could not apply the change. Try again."), await routing.StopAsync());
        Assert.False(routing.Busy);
    }

    // --- Turning a cable on --------------------------------------------------

    [Fact]
    public async Task TurningACableOnWaitsForWindowsRestoresDefaultsAndRoutes()
    {
        var windows = new ScriptedEndpoints(playbackEnabled: false, recordingEnabled: false) { TurnsOnAfterLooks = 3 };
        var (routing, engine) = await ScriptedAsync(windows);

        var change = await routing.UseAsync(routing.Cables[0]);

        Assert.Equal(CableChange.Done, change);
        Assert.Equal(["enable v-play", "enable v-rec", "restore"], windows.Calls);
        Assert.Equal(1 + 3, windows.Looks);
        Assert.Equal("speakers", windows.Current[(0, 0)]);
        Assert.Equal("mic", windows.Current[(1, 0)]);
        Assert.Equal(["configure"], engine.Commands);
        Assert.Equal("v-play", engine.Output);
        Assert.Equal("headphones", engine.OutputBeforeCable);
    }

    [Fact]
    public async Task TurningOnOnlyTheSideThatIsOff()
    {
        var windows = new ScriptedEndpoints(playbackEnabled: true, recordingEnabled: false) { TurnsOnAfterLooks = 1 };
        var (routing, _) = await ScriptedAsync(windows);

        Assert.Equal(CableChange.Done, await routing.UseAsync(routing.Cables[0]));
        Assert.Equal(["enable v-rec", "restore"], windows.Calls);
    }

    [Fact]
    public async Task ACableThatNeverTurnsOnFailsAfterTenLooksWithDefaultsRestored()
    {
        var windows = new ScriptedEndpoints(playbackEnabled: false, recordingEnabled: false) { TurnsOnAfterLooks = int.MaxValue };
        var (routing, engine) = await ScriptedAsync(windows);
        var cable = routing.Cables[0];

        var change = await routing.UseAsync(cable);

        Assert.Equal(CableChange.Failed($"{cable.Name} did not turn on. Enable both devices in Windows sound settings."), change);
        Assert.Equal(1 + 10, windows.Looks);
        Assert.Equal("speakers", windows.Current[(0, 0)]);
        Assert.Equal("mic", windows.Current[(1, 0)]);
        Assert.Empty(engine.Commands);
        Assert.Null(engine.OutputBeforeCable);
    }

    [Fact]
    public async Task ADefaultThatCannotBeRestoredFailsTheChange()
    {
        var windows = new ScriptedEndpoints(playbackEnabled: false, recordingEnabled: false) { TurnsOnAfterLooks = 1, RestoreProblem = "Could not keep your default." };
        var (routing, engine) = await ScriptedAsync(windows);

        Assert.Equal(CableChange.Failed("Could not keep your default."), await routing.UseAsync(routing.Cables[0]));
        Assert.Empty(engine.Commands);
        Assert.Null(engine.OutputBeforeCable);
    }

    [Fact]
    public async Task EnableAndRestoreProblemsAreBothReported()
    {
        var windows = new ScriptedEndpoints(playbackEnabled: false, recordingEnabled: false) { RestoreProblem = "Could not keep your default." };
        windows.EnableProblems["v-rec"] = "Could not enable recording.";
        var (routing, engine) = await ScriptedAsync(windows);

        Assert.Equal(CableChange.Failed("Could not enable recording. Could not keep your default."), await routing.UseAsync(routing.Cables[0]));
        Assert.Empty(engine.Commands);
    }

    // --- Formats and levels before routing -----------------------------------

    [Fact]
    public async Task MismatchedFormatsThatCannotBeMatchedFailWithoutRouting()
    {
        var windows = new ScriptedEndpoints(true, true) { MatchProblem = "Could not match the formats." };
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Failed("Could not match the formats."), await routing.UseAsync(Steam(recordingRate: 44100)));
        Assert.Equal(["match"], windows.Calls);
        Assert.Empty(engine.Commands);
        Assert.Null(engine.OutputBeforeCable);
    }

    [Fact]
    public async Task MismatchedFormatsThatAreMatchedRoute()
    {
        var windows = new ScriptedEndpoints(true, true);
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Done, await routing.UseAsync(Steam(recordingRate: 44100)));
        Assert.Equal(["match"], windows.Calls);
        Assert.Equal(["configure"], engine.Commands);
    }

    [Fact]
    public async Task ACableThatConvertsNeedsNoFormatMatch()
    {
        var windows = new ScriptedEndpoints(true, true);
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Done, await routing.UseAsync(Steam(recordingRate: 44100, copies: false)));
        Assert.Empty(windows.Calls);
    }

    [Fact]
    public async Task OnlySidesWithALevelAreReset()
    {
        var windows = new ScriptedEndpoints(true, true);
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Done, await routing.UseAsync(Steam(playbackLevel: -6)));
        Assert.Equal(["reset steam-play"], windows.Calls);
        Assert.Equal(["configure"], engine.Commands);
    }

    [Fact]
    public async Task ALevelThatCannotBeResetFailsWithoutRouting()
    {
        var windows = new ScriptedEndpoints(true, true);
        windows.ResetProblems["steam-rec"] = "Could not reset the level.";
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Failed("Could not reset the level."), await routing.UseAsync(Steam(playbackLevel: -6, recordingLevel: -6)));
        Assert.Equal(["reset steam-play", "reset steam-rec"], windows.Calls);
        Assert.Empty(engine.Commands);
        Assert.Null(engine.OutputBeforeCable);
    }

    // --- Repairs ---------------------------------------------------------------

    [Fact]
    public async Task UnmuteKeepsTheOutputAndMonitor()
    {
        var engine = new FakeEngine("headphones", running: true, muted: true);
        var routing = new CableRouting(new ScriptedEndpoints(true, true), engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Done, await routing.RepairAsync(CableAction.Unmute, null));
        Assert.Equal(["configure"], engine.Commands);
        Assert.False(engine.Settings.Muted);
        Assert.Equal("headphones", engine.Output);
        Assert.Equal("headphones", engine.Settings.MonitorDeviceId);
    }

    [Fact]
    public async Task StartOnlyStarts()
    {
        var engine = new FakeEngine("headphones", running: false);
        var routing = new CableRouting(new ScriptedEndpoints(true, true), engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Done, await routing.RepairAsync(CableAction.Start, null));
        Assert.Equal(["start"], engine.Commands);
    }

    [Fact]
    public async Task RepairsTheEngineCannotApplyAreFailed()
    {
        var engine = new FakeEngine("headphones", running: false) { StartThrows = true, ConfigureThrows = new IOException("lost") };
        var routing = new CableRouting(new ScriptedEndpoints(true, true), engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Failed("yap could not apply the change. Try again."), await routing.RepairAsync(CableAction.Start, null));
        Assert.Equal(CableChange.Failed("yap could not apply the change. Try again."), await routing.RepairAsync(CableAction.Unmute, null));
    }

    [Fact]
    public async Task WindowsRepairsWithoutACableDoNothing()
    {
        var windows = new ScriptedEndpoints(true, true) { MatchProblem = "unused" };
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);

        Assert.Equal(CableChange.Done, await routing.RepairAsync(CableAction.MatchFormats, null));
        Assert.Equal(CableChange.Done, await routing.RepairAsync(CableAction.ResetLevels, null));
        Assert.Empty(windows.Calls);
        Assert.Empty(engine.Commands);
    }

    [Fact]
    public async Task WindowsRepairsReportTheirProblem()
    {
        var windows = new ScriptedEndpoints(true, true) { MatchProblem = "Could not match the formats." };
        windows.ResetProblems["steam-play"] = "Could not reset the level.";
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);
        var cable = Steam(playbackLevel: -6, recordingLevel: -6);

        Assert.Equal(CableChange.Failed("Could not match the formats."), await routing.RepairAsync(CableAction.MatchFormats, cable));
        Assert.Equal(CableChange.Failed("Could not reset the level."), await routing.RepairAsync(CableAction.ResetLevels, cable));
        // The first side that fails stops the reset.
        Assert.Equal(["match", "reset steam-play"], windows.Calls);
        Assert.Empty(engine.Commands);
    }

    // --- One change at a time ------------------------------------------------

    [Fact]
    public async Task AChangeInFlightRejectsAnother()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        var busy = new List<bool>();
        routing.BusyChanged += () => busy.Add(routing.Busy);
        var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        engine.Gate = gate;

        var first = routing.UseAsync(routing.Cables[0]);
        Assert.True(routing.Busy);
        var stillApplying = CableChange.Failed("yap is still applying the previous change. Try again in a moment.");
        Assert.Equal(stillApplying, await routing.StopAsync());
        Assert.Equal(stillApplying, await routing.RepairAsync(CableAction.Start, null));
        Assert.True(routing.Busy);

        gate.SetResult();
        Assert.Equal(CableChange.Done, await first);
        Assert.Equal(["configure"], engine.Commands);
        Assert.Equal([true, false], busy);
        Assert.False(routing.Busy);
    }

    [Fact]
    public async Task AChangeThatThrowsStillEndsBusy()
    {
        var (routing, engine) = await RouteAsync("headphones", running: true);
        var busy = new List<bool>();
        routing.BusyChanged += () => busy.Add(routing.Busy);
        engine.ConfigureThrows = new InvalidOperationException("broken");

        await Assert.ThrowsAsync<InvalidOperationException>(() => routing.UseAsync(routing.Cables[0]));
        Assert.Equal([true, false], busy);
        Assert.False(routing.Busy);
    }

    [Fact]
    public async Task ClosingDuringAChangeEndsItQuietly()
    {
        var windows = new ScriptedEndpoints(playbackEnabled: false, recordingEnabled: false) { TurnsOnAfterLooks = int.MaxValue };
        var engine = new FakeEngine("headphones");
        using var lifetime = new CancellationTokenSource();
        var routing = new CableRouting(windows, engine, engine, lifetime.Token, poll: TimeSpan.FromMinutes(1));
        Assert.NotNull(await routing.RefreshAsync());

        var change = routing.UseAsync(routing.Cables[0]);
        Assert.True(routing.Busy);
        await lifetime.CancelAsync();

        Assert.Equal(CableChange.Done, await change);
        Assert.False(routing.Busy);
        Assert.Empty(engine.Commands);
        Assert.Equal("speakers", windows.Current[(0, 0)]);
    }

    [Fact]
    public async Task OnlyTheNewestLookAtWindowsCounts()
    {
        var windows = new GatedEndpoints();
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        windows.Block = release.Task;
        windows.Data = [new("old-play", "CABLE Input (VB-Audio Virtual Cable)", true, true, 48000, 2),
            new("old-rec", "CABLE Output (VB-Audio Virtual Cable)", false, true, 48000, 2)];

        var older = routing.RefreshAsync();
        await windows.Entered.Task;
        windows.Block = null;
        windows.Data = new InstalledEndpoints().Snapshot();
        var newer = await routing.RefreshAsync();
        release.SetResult();

        Assert.Null(await older);
        Assert.Equal(2, newer!.Count);
        Assert.Equal(["a-play", "v-play"], routing.Cables.Select(cable => cable.Playback.Id));
    }

    // --- Which defaults to put back ------------------------------------------

    [Fact]
    public void OnlyDefaultsWindowsMovedOntoTheCableAreRestored()
    {
        var cable = Pair("cable");
        var before = new Dictionary<(int, int), string>
        {
            [(0, 0)] = "speakers", [(0, 1)] = "speakers", [(0, 2)] = "headset",
            [(1, 0)] = "mic", [(1, 1)] = "mic", [(1, 2)] = "cable-mic",
        };
        var now = new Dictionary<(int, int), string>
        {
            // Moved onto the cable, for several roles: restored.
            [(0, 0)] = "cable", [(0, 1)] = "CABLE",
            // Moved elsewhere by the user or another app: left alone.
            [(0, 2)] = "monitor",
            // The capture side compares against the recording id, not the playback id.
            [(1, 0)] = "cable-mic", [(1, 1)] = "cable",
            // Already what it was: skipped.
            [(1, 2)] = "cable-mic",
        };

        var restore = CableRouting.DefaultsToRestore(before, now, cable).OrderBy(entry => (entry.Flow, entry.Role)).ToList();

        Assert.Equal([(0, 0, "speakers"), (0, 1, "speakers"), (1, 0, "mic")], restore);
    }

    [Fact]
    public void DefaultsWindowsNoLongerReportAreLeftAlone()
    {
        var before = new Dictionary<(int, int), string> { [(0, 0)] = "speakers" };

        Assert.Empty(CableRouting.DefaultsToRestore(before, new Dictionary<(int, int), string>(), Pair("cable")));
    }

    [Fact]
    public void ProblemsAreJoinedOnceEach()
    {
        Assert.Null(CableRouting.JoinProblems([null, null]));
        Assert.Equal("A. B.", CableRouting.JoinProblems(["A.", null, "B.", "A."]));
    }

    private static Cable Steam(int recordingRate = 48000, bool copies = true, float? playbackLevel = null, float? recordingLevel = null) => new("Steam",
        new("steam-play", "Speakers (Steam Streaming Microphone)", true, true, 48000, 2, playbackLevel),
        new("steam-rec", "Microphone (Steam Streaming Microphone)", false, true, recordingRate, 2, recordingLevel), copies);

    /// <summary>A VB-Audio cable that may be off, found the way the card finds it, and a running engine sending to headphones.</summary>
    private static async Task<(CableRouting Routing, FakeEngine Engine)> ScriptedAsync(ScriptedEndpoints windows)
    {
        var engine = new FakeEngine("headphones");
        var routing = new CableRouting(windows, engine, engine, CancellationToken.None, poll: TimeSpan.Zero);
        Assert.NotNull(await routing.RefreshAsync());
        Assert.Single(routing.Cables);
        return (routing, engine);
    }

    /// <summary>Two enabled cables, found the way the card finds them, and an engine sending to <paramref name="output"/>.</summary>
    private static async Task<(CableRouting Routing, FakeEngine Engine)> RouteAsync(string? output, bool running)
    {
        var engine = new FakeEngine(output, running);
        var routing = new CableRouting(new InstalledEndpoints(), engine, engine, CancellationToken.None);
        Assert.NotNull(await routing.RefreshAsync());
        Assert.Equal(2, routing.Cables.Count);
        return (routing, engine);
    }

    private sealed class InstalledEndpoints : ICableEndpoints
    {
        public IReadOnlyList<CableEndpoint> Snapshot() =>
        [
            new("a-play", "CABLE-A Input (VB-Audio Cable A)", true, true, 48000, 2),
            new("a-rec", "CABLE-A Output (VB-Audio Cable A)", false, true, 48000, 2),
            new("v-play", "CABLE Input (VB-Audio Virtual Cable)", true, true, 48000, 2),
            new("v-rec", "CABLE Output (VB-Audio Virtual Cable)", false, true, 48000, 2),
        ];
        public IReadOnlyDictionary<(int Flow, int Role), string> Defaults() => new Dictionary<(int, int), string>();
        public string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable) => null;
        public string? Enable(CableEndpoint endpoint) => throw new InvalidOperationException("Both cables are on.");
        public string? MatchFormats(Cable cable) => null;
        public string? ResetLevel(CableEndpoint endpoint) => null;
    }

    /// <summary>An engine that applies what it is sent, unless told to refuse or fail.</summary>
    private sealed class FakeEngine(string? output, bool running = true, bool muted = false) : ICableEngine, ICableMemory, ICableEngineSession
    {
        public AudioSettings Settings { get; set; } = new(running, "mic", output, null, 0, muted, false,
            MonitorEnabled: true, MonitorDeviceId: output);
        public List<string> Commands { get; } = [];
        /// <summary>While set, configure waits for it: a change in flight.</summary>
        public TaskCompletionSource? Gate { get; set; }
        /// <summary>Thrown by configure; an <see cref="IOException"/> is a lost connection.</summary>
        public Exception? ConfigureThrows { get; set; }
        public bool RefuseOutput { get; set; }
        public bool StartThrows { get; set; }
        public string? StartError { get; set; }
        public string? ConfigureError { get; set; }
        public string? OutputBeforeCable { get; set; }
        public string? Output => Settings.RenderDeviceId;

        public async Task<bool> RunAsync(Func<ICableEngineSession, Task> steps)
        {
            // Like MainWindow: a lost connection ends the command without a reply.
            try { await steps(this); return true; }
            catch (IOException) { return false; }
        }

        public async Task<AudioState> ConfigureAsync(AudioConfiguration configuration)
        {
            Commands.Add("configure");
            if (Gate is { } gate) { await gate.Task; }
            if (ConfigureThrows is { } error) { throw error; }
            Settings = Settings with
            {
                RenderDeviceId = RefuseOutput ? Settings.RenderDeviceId : configuration.RenderDeviceId,
                Muted = configuration.Muted,
                MonitorEnabled = configuration.MonitorEnabled,
                MonitorDeviceId = configuration.MonitorDeviceId,
            };
            return State(ConfigureError);
        }

        public Task<AudioState> StartAsync()
        {
            Commands.Add("start");
            if (StartThrows) { throw new IOException("The engine closed the connection."); }
            if (StartError is null) { Settings = Settings with { Enabled = true }; }
            return Task.FromResult(State(StartError));
        }

        private AudioState State(string? error) => new(
            !Settings.Enabled ? AudioStatus.Stopped : error is null ? AudioStatus.Running : AudioStatus.Recovering,
            error, Settings, null);
    }

    private sealed class PartialEnableEndpoints : ICableEndpoints
    {
        public string DefaultPlayback { get; private set; } = "speakers";
        public IReadOnlyList<CableEndpoint> Snapshot() => [];
        public IReadOnlyDictionary<(int Flow, int Role), string> Defaults() =>
            new Dictionary<(int, int), string> { [(0, 0)] = DefaultPlayback };

        public string? Enable(CableEndpoint endpoint)
        {
            if (!endpoint.Playback) { return "Could not enable recording."; }
            DefaultPlayback = endpoint.Id;
            return null;
        }

        public string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable)
        {
            foreach (var (_, _, id) in CableRouting.DefaultsToRestore(before, Defaults(), cable)) { DefaultPlayback = id; }
            return null;
        }

        public string? MatchFormats(Cable cable) => null;
        public string? ResetLevel(CableEndpoint endpoint) => null;
    }

    /// <summary>
    /// A simulated Windows with one VB-Audio cable. Turning a side on makes it the
    /// default for the console role, as Windows can, and it shows as on after a few looks.
    /// </summary>
    private sealed class ScriptedEndpoints(bool playbackEnabled, bool recordingEnabled) : ICableEndpoints
    {
        private bool _playback = playbackEnabled, _recording = recordingEnabled;
        private int _turningOn = -1;
        public int TurnsOnAfterLooks { get; init; }
        public int Looks { get; private set; }
        public string? RestoreProblem { get; init; }
        public string? MatchProblem { get; init; }
        public Dictionary<string, string> EnableProblems { get; } = [];
        public Dictionary<string, string> ResetProblems { get; } = [];
        public Dictionary<(int Flow, int Role), string> Current { get; } = new() { [(0, 0)] = "speakers", [(1, 0)] = "mic" };
        public List<string> Calls { get; } = [];

        public IReadOnlyList<CableEndpoint> Snapshot()
        {
            Looks++;
            if (_turningOn >= 0 && Looks - _turningOn >= TurnsOnAfterLooks) { _playback = _recording = true; }
            return
            [
                new("v-play", "CABLE Input (VB-Audio Virtual Cable)", true, _playback, 48000, 2),
                new("v-rec", "CABLE Output (VB-Audio Virtual Cable)", false, _recording, 48000, 2),
            ];
        }

        public IReadOnlyDictionary<(int Flow, int Role), string> Defaults() => new Dictionary<(int Flow, int Role), string>(Current);

        public string? Enable(CableEndpoint endpoint)
        {
            Calls.Add($"enable {endpoint.Id}");
            if (EnableProblems.TryGetValue(endpoint.Id, out var problem)) { return problem; }
            Current[(endpoint.Playback ? 0 : 1, 0)] = endpoint.Id;
            if (_turningOn < 0) { _turningOn = Looks; }
            return null;
        }

        public string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable)
        {
            Calls.Add("restore");
            foreach (var (flow, role, id) in CableRouting.DefaultsToRestore(before, Current, cable)) { Current[(flow, role)] = id; }
            return RestoreProblem;
        }

        public string? MatchFormats(Cable cable) { Calls.Add("match"); return MatchProblem; }

        public string? ResetLevel(CableEndpoint endpoint)
        {
            Calls.Add($"reset {endpoint.Id}");
            return ResetProblems.GetValueOrDefault(endpoint.Id);
        }
    }

    /// <summary>Windows whose look can be held part way, to overlap two looks.</summary>
    private sealed class GatedEndpoints : ICableEndpoints
    {
        public IReadOnlyList<CableEndpoint> Data { get; set; } = [];
        public Task? Block { get; set; }
        public TaskCompletionSource Entered { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public IReadOnlyList<CableEndpoint> Snapshot()
        {
            var data = Data;
            var block = Block;
            Entered.TrySetResult();
            block?.Wait();
            return data;
        }

        public IReadOnlyDictionary<(int Flow, int Role), string> Defaults() => new Dictionary<(int, int), string>();
        public string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable) => null;
        public string? Enable(CableEndpoint endpoint) => null;
        public string? MatchFormats(Cable cable) => null;
        public string? ResetLevel(CableEndpoint endpoint) => null;
    }
}
