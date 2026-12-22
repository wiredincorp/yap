using System.Diagnostics;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>
/// Exercises the client against the real engine process over a real named pipe:
/// the same seam the WinUI app uses. Each test gets its own pipe name so tests
/// never share an engine with each other or with a running app.
/// </summary>
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class EngineIntegrationTests
{
    private readonly Xunit.Abstractions.ITestOutputHelper _output;
    public EngineIntegrationTests(Xunit.Abstractions.ITestOutputHelper output) => _output = output;
    private static EngineLaunchOptions UniqueEngine() => new()
    {
        PipeName = $"MicChain.Engine.test.{Environment.ProcessId}.{Guid.NewGuid():N}",
        Ephemeral = true,
        ExitWhenIdle = true,
    };

    /// <summary>
    /// Starts audio with ASIO off: a test engine must not open an interface's ASIO driver
    /// that a live yap may be streaming on. Everything else stays as configured.
    /// </summary>
    private static async Task<AudioState> StartWithoutAsioAsync(EngineConnection engine)
    {
        var s = (await engine.GetAudioStateAsync()).Settings;
        var state = await engine.ConfigureAudioAsync(new(s.CaptureDeviceId, s.RenderDeviceId, s.CaptureChannel, s.GainDb, s.Muted,
            s.LowLatency, s.MonitorEnabled, s.MonitorDeviceId, EnginePreset: EnginePreset.Custom, Asio: false));
        Assert.False(state.Settings.Asio);
        return await engine.StartAudioAsync();
    }

    [Fact]
    public async Task Starts_the_engine_and_completes_the_handshake()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());

        Assert.Equal("yap-engine", engine.Info.Engine);
        Assert.Equal(EngineProtocol.Version, engine.Info.Protocol);
        Assert.NotEqual((uint)Environment.ProcessId, engine.Info.Pid);
    }

    [Fact]
    public async Task The_sound_check_round_trips_and_asks_for_running_audio()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        Assert.True(MicChain.App.SoundCheckFlow.Supported(engine.Info.Capabilities));

        var state = await engine.GetSoundCheckAsync();
        Assert.Equal("idle", state.Phase);
        Assert.Null(state.Error);
        // A fresh engine has audio stopped, so no device is opened here.
        var refused = await Assert.ThrowsAnyAsync<EngineException>(() => engine.StartSoundCheckAsync());
        Assert.Contains("start audio", refused.Message);
        Assert.Equal("idle", (await engine.StopSoundCheckAsync()).Phase);
    }

    [Fact]
    public async Task Lists_audio_devices_from_the_engine()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());

        var list = await engine.ListDevicesAsync();

        // Holds on any machine, including one with no audio endpoints.
        Assert.All(list.Devices, device =>
        {
            Assert.False(string.IsNullOrEmpty(device.Id));
            Assert.False(string.IsNullOrEmpty(device.Name));
            Assert.True(Enum.IsDefined(device.Flow));
        });
        Assert.True(list.Devices.Count(d => d is { Flow: DataFlow.Capture, IsDefault: true }) <= 1);
        Assert.True(list.Devices.Count(d => d is { Flow: DataFlow.Render, IsDefault: true }) <= 1);
    }

    [Fact]
    public async Task A_second_client_reuses_the_running_engine()
    {
        var options = UniqueEngine();
        await using var first = await EngineLauncher.ConnectOrStartAsync(options);

        await using var second = await EngineLauncher.ConnectOrStartAsync(options);

        Assert.Equal(first.Info.Pid, second.Info.Pid);
    }

    [Fact]
    public async Task Engine_errors_surface_as_EngineException()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());

        var error = await Assert.ThrowsAsync<EngineException>(() =>
            engine.RequestAsync("no.such.method", EngineJsonContext.Default.EngineInfo, CancellationToken.None));

        Assert.Equal("unknown_method", error.Code);
    }

    [Fact]
    public async Task The_level_check_answers_and_needs_running_audio()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        Assert.Contains("level.check.v1", engine.Info.Capabilities ?? []);

        var idle = await engine.CheckLevelAsync(start: false);
        Assert.False(idle.Measuring);
        Assert.Null(idle.SpeechPeakDb);
        Assert.Null(idle.Error);

        // Audio starts stopped in a new engine, so a check has nothing to listen to.
        var refused = await Assert.ThrowsAsync<EngineException>(() => engine.CheckLevelAsync(start: true));
        Assert.Contains("not running", refused.Message);
    }

    [Fact]
    public async Task The_engine_exits_when_its_last_client_leaves()
    {
        var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        using var process = Process.GetProcessById((int)engine.Info.Pid);

        await engine.DisposeAsync();

        Assert.True(process.WaitForExit(TimeSpan.FromSeconds(10)), "engine process should exit once idle");
    }

    [Fact]
    public async Task Losing_the_engine_raises_Disconnected_and_fails_requests()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        var disconnected = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        engine.Disconnected += (_, _) => disconnected.TrySetResult();
        using var process = Process.GetProcessById((int)engine.Info.Pid);

        process.Kill();

        await disconnected.Task.WaitAsync(TimeSpan.FromSeconds(10));
        await Assert.ThrowsAsync<EngineDisconnectedException>(() => engine.ListDevicesAsync());
    }

    [Fact]
    public async Task Looking_for_an_engine_finds_its_pipe_without_connecting()
    {
        var name = UniqueEngine().PipeName;
        Assert.False(EngineLauncher.PipeExists(name));

        // One instance, so a check that connected would leave no room for the client below.
        await using var server = new System.IO.Pipes.NamedPipeServerStream(name, System.IO.Pipes.PipeDirection.InOut, 1,
            System.IO.Pipes.PipeTransmissionMode.Byte, System.IO.Pipes.PipeOptions.Asynchronous);
        var connected = server.WaitForConnectionAsync();
        Assert.True(EngineLauncher.PipeExists(name));
        Assert.True(EngineLauncher.PipeExists(name));
        Assert.False(connected.IsCompleted);

        await using var client = new System.IO.Pipes.NamedPipeClientStream(".", name, System.IO.Pipes.PipeDirection.InOut, System.IO.Pipes.PipeOptions.Asynchronous);
        await client.ConnectAsync(5000);
        await connected.WaitAsync(TimeSpan.FromSeconds(5));
        // The only instance is in use: an engine that is busy still exists.
        Assert.True(EngineLauncher.PipeExists(name));
    }

    [Fact]
    public async Task A_missing_engine_binary_is_reported_clearly()
    {
        var options = UniqueEngine() with { EnginePath = Path.Combine(Path.GetTempPath(), "no-such-engine.exe") };

        var error = await Assert.ThrowsAsync<EngineStartException>(() => EngineLauncher.ConnectOrStartAsync(options));

        Assert.Contains("no-such-engine.exe", error.Message);
    }

    [Fact]
    public async Task Configuration_round_trips_and_null_restores_default_devices()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        var configuration = new AudioConfiguration("missing-mic", "missing-output", 1, -9, true, false);
        var state = await engine.ConfigureAudioAsync(configuration);
        Assert.Equal("missing-mic", state.Settings.CaptureDeviceId);
        Assert.Equal(1, state.Settings.CaptureChannel);
        Assert.Equal(InputChannels.Mono, state.Settings.InputChannels);
        Assert.Equal(-9, state.Settings.GainDb);
        Assert.True(state.Settings.Muted);
        Assert.Contains("audio.inputChannels.v1", engine.Info.Capabilities ?? []);
        state = await engine.ConfigureAudioAsync(configuration with { InputChannels = InputChannels.Mix });
        Assert.Equal(InputChannels.Mix, state.Settings.InputChannels);
        Assert.Equal(1, state.Settings.CaptureChannel);

        var error = await Assert.ThrowsAsync<EngineException>(() =>
            engine.ConfigureAudioAsync(configuration with { GainDb = 999 }));
        Assert.Equal("invalid_params", error.Code);
        state = await engine.ConfigureAudioAsync(configuration with { CaptureDeviceId = null, RenderDeviceId = null, CaptureChannel = null });
        Assert.Null(state.Settings.CaptureDeviceId);
        Assert.Null(state.Settings.RenderDeviceId);
        Assert.Null(state.Settings.CaptureChannel);
        Assert.Equal(-9, state.Settings.GainDb);
    }

    [Fact]
    public async Task Missing_microphone_falls_back_to_the_default_with_a_notice_and_can_be_stopped()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        await engine.ConfigureAudioAsync(new("no-such-microphone", null, null, 0, true, true));
        var state = await StartWithoutAsioAsync(engine);
        // The saved choice is kept, so the microphone is used again when it comes back.
        Assert.Equal("no-such-microphone", state.Settings.CaptureDeviceId);
        Assert.Contains(state.DeviceFallbacks ?? [], fallback => fallback.Role == "capture");
        Assert.True(state.Status is AudioStatus.Running or AudioStatus.Recovering);
        Assert.True(state.Settings.Enabled);
        state = await engine.StopAudioAsync();
        Assert.Equal(AudioStatus.Stopped, state.Status);
        Assert.Null(state.Error);
    }

    [Fact]
    public async Task Muted_hardware_stream_survives_disconnect_and_pushes_meters_after_reconnect()
    {
        var options = UniqueEngine();
        await using var first = await EngineLauncher.ConnectOrStartAsync(options);
        using var process = Process.GetProcessById((int)first.Info.Pid);
        await first.ConfigureAudioAsync(new(null, null, null, 0, true, true));
        var state = await StartWithoutAsioAsync(first);
        Assert.True(state.Settings.Enabled);
        await first.DisposeAsync();
        Assert.False(process.HasExited);
        await using var second = await EngineLauncher.ConnectOrStartAsync(options);
        try
        {
            Assert.Equal((uint)process.Id, second.Info.Pid);
            if (state.Status == AudioStatus.Running)
            {
                var meter = new TaskCompletionSource<AudioMeters>(TaskCreationOptions.RunContinuationsAsynchronously);
                second.AudioMetersChanged += (_, value) =>
                {
                    if (value.CaptureFrames > 0 && value.RenderFrames > 0) { meter.TrySetResult(value); }
                };
                var value = await meter.Task.WaitAsync(TimeSpan.FromSeconds(10));
                Assert.Equal(0, value.OutputPeak);
                Assert.True(value.LatencyMs > 0);
            }
            else
            {
                Assert.Equal(AudioStatus.Recovering, state.Status);
                Assert.NotNull(state.Error);
            }
        }
        finally { await second.StopAudioAsync(); }
    }

    [Fact]
    public async Task The_delay_breakdown_adds_up_while_audio_runs_and_is_refused_while_stopped()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        Assert.Contains("audio.delay.v1", engine.Info.Capabilities ?? []);
        var stopped = await Assert.ThrowsAsync<EngineException>(() => engine.GetDelayAsync());
        Assert.Equal("invalid_params", stopped.Code);

        await engine.ConfigureAudioAsync(new(null, null, null, 0, true, true));
        var state = await StartWithoutAsioAsync(engine);
        try
        {
            if (state.Status != AudioStatus.Running) { Assert.NotNull(state.Error); return; }
            var delay = await engine.GetDelayAsync();
            Assert.Equal(state.Streams!.SampleRate, delay.SampleRate);
            Assert.True(delay.PathMs > 0);
            Assert.Equal(delay.PathMs, delay.InputMs + delay.MarginMs + delay.OutputBufferMs + delay.OutputMs, 2);
            Assert.Equal(delay.TotalMs, delay.PathMs + delay.EffectsMs, 2);
            Assert.Empty(delay.Effects);
            Assert.NotEmpty(DelayList.Rows(delay));
        }
        finally { await engine.StopAudioAsync(); }
    }

    [Fact]
    public async Task Shutdown_replies_then_exits_a_persistent_engine()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine() with { ExitWhenIdle = false });
        using var process = Process.GetProcessById((int)engine.Info.Pid);
        await engine.ShutdownAsync();
        Assert.True(process.WaitForExit(TimeSpan.FromSeconds(10)));
    }

    [Fact]
    public async Task Settings_and_enabled_intent_survive_an_engine_restart()
    {
        var folder = Path.Combine(Path.GetTempPath(), $"micchain-persist-{Guid.NewGuid():N}");
        var options = UniqueEngine() with
        {
            Ephemeral = false, ExitWhenIdle = false, SettingsPath = Path.Combine(folder, "settings.json")
        };
        try
        {
            await using (var first = await EngineLauncher.ConnectOrStartAsync(options))
            {
                await first.ConfigureAudioAsync(new("missing-persistence-test-mic", null, 0, -12, true, false));
                await StartWithoutAsioAsync(first);
                using var process = Process.GetProcessById((int)first.Info.Pid);
                await first.ShutdownAsync();
                Assert.True(process.WaitForExit(TimeSpan.FromSeconds(10)));
            }
            await using var second = await EngineLauncher.ConnectOrStartAsync(options);
            try
            {
                var state = await second.GetAudioStateAsync();
                Assert.True(state.Settings.Enabled);
                Assert.True(state.Settings.Muted);
                Assert.Equal(-12, state.Settings.GainDb);
                Assert.Equal(0, state.Settings.CaptureChannel);
                Assert.Equal("missing-persistence-test-mic", state.Settings.CaptureDeviceId);
                Assert.Contains(state.DeviceFallbacks ?? [], fallback => fallback.Role == "capture");
                Assert.True(state.Status is AudioStatus.Running or AudioStatus.Recovering);
                state = await second.ConfigureAudioAsync(new(null, null, null, -12, true, false));
                Assert.Empty(state.DeviceFallbacks ?? []);
                Assert.True(state.Settings.Enabled);
                Assert.True(state.Status is AudioStatus.Running or AudioStatus.Recovering);
            }
            finally
            {
                using var process = Process.GetProcessById((int)second.Info.Pid);
                await second.ShutdownAsync();
                Assert.True(process.WaitForExit(TimeSpan.FromSeconds(10)));
            }
        }
        finally { if (Directory.Exists(folder)) { Directory.Delete(folder, recursive: true); } }
    }

    [Fact]
    public async Task Large_preset_import_preserves_escaped_plugin_state()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        var json = """{"version":1,"name":"large","chain":{"bypassed":false,"effects":[{"kind":"plugin","plugin":{"path":"test.vst3","classId":"0123456789ABCDEF0123456789ABCDEF","state":"STATE"}}]}}"""
            .Replace("STATE", new string('+', 128 * 1024)).PadRight(5 * 1024 * 1024);
        await engine.ImportPresetAsync(json);
        Assert.Equal(json, (await engine.ExportPresetAsync("large")).Json);
    }

    [Fact]
    public async Task Chain_presets_round_trip_exactly_and_reject_invalid_updates()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        var effects = Enum.GetValues<EffectKind>().Where(kind => kind != EffectKind.Plugin).Select(kind => new EffectConfig { Kind = kind }).ToArray();
        var state = await engine.SetChainAsync(new(false, effects));
        Assert.Equal(effects, state.Settings.Chain!.Effects);
        await engine.SavePresetAsync("voice");
        var document = await engine.ExportPresetAsync("voice");
        Assert.Contains("\"highPass\"", document.Json);
        var imported = "  " + document.Json.Replace("\n", "\r\n");
        await engine.ImportPresetAsync(imported);
        Assert.Equal(imported, (await engine.ExportPresetAsync("voice")).Json);
        await engine.SetChainAsync(new(true, []));
        state = await engine.LoadPresetAsync("voice");
        Assert.False(state.Settings.Chain!.Bypassed);
        Assert.Equal(effects, state.Settings.Chain.Effects);
        var error = await Assert.ThrowsAsync<EngineException>(() =>
            engine.SetChainAsync(new(false, [new EffectConfig { GainDb = 99 }])));
        Assert.Equal("invalid_params", error.Code);
        Assert.Equal(effects, (await engine.GetAudioStateAsync()).Settings.Chain!.Effects);
        await Assert.ThrowsAsync<EngineException>(() => engine.SavePresetAsync("../escape"));
        await Assert.ThrowsAsync<EngineException>(() => engine.ImportPresetAsync(document.Json.Replace("\"version\": 1", "\"version\": 999")));
        var listed = await engine.ListPresetsAsync();
        Assert.Contains("voice", listed.Names);
        Assert.Contains(PresetDocuments.ManageCapability, engine.Info.Capabilities ?? []);
        Assert.True(listed.Modified?.TryGetValue("voice", out var savedAt) == true && savedAt > 0);
        var afterDelete = await engine.DeletePresetAsync("voice");
        Assert.DoesNotContain("voice", afterDelete.Names);
        await Assert.ThrowsAsync<EngineException>(() => engine.DeletePresetAsync("voice"));
    }

    [Fact]
    public async Task Live_chain_edits_and_preset_switches_keep_streams_open()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        var chain = new ChainConfig(false, Enum.GetValues<EffectKind>().Where(kind => kind != EffectKind.Plugin).Select(kind => new EffectConfig { Kind = kind }).ToArray());
        await engine.SetChainAsync(chain);
        await engine.SavePresetAsync("voice");
        await engine.SetChainAsync(new(true, chain.Effects));
        await engine.SavePresetAsync("bypass");
        var state = await StartWithoutAsioAsync(engine);
        if (state.Status != AudioStatus.Running)
        {
            _output.WriteLine($"Hardware unavailable: {state.Error}");
            Assert.NotNull(state.Error); await engine.StopAudioAsync(); return;
        }
        AudioMeters? latest = null;
        engine.AudioMetersChanged += (_, value) => Volatile.Write(ref latest, value);
        try
        {
            await Task.Delay(1000);
            var before = Volatile.Read(ref latest);
            Assert.NotNull(before);
            for (var edit = 0; edit < 60; edit++)
            {
                if (edit % 3 == 0) { await engine.LoadPresetAsync(edit % 2 == 0 ? "voice" : "bypass"); }
                else
                {
                    var effects = chain.Effects.Select(e => e with { GainDb = edit % 2 == 0 ? -3 : 0 }).ToArray();
                    await engine.SetChainAsync(new(false, effects));
                }
                await Task.Delay(60);
            }
            await Task.Delay(200);
            var after = Volatile.Read(ref latest)!;
            _output.WriteLine(System.Text.Json.JsonSerializer.Serialize(new { state.Streams, Before = before, After = after }));
            Assert.Equal(AudioStatus.Running, (await engine.GetAudioStateAsync()).Status);
            Assert.True(after.CaptureFrames > before.CaptureFrames);
            Assert.True(after.RenderFrames > before.RenderFrames);
            Assert.True(after.ChainUpdates >= before.ChainUpdates + 60);
            Assert.Equal(before.CaptureGlitches, after.CaptureGlitches);
            Assert.Equal(before.DroppedFrames, after.DroppedFrames);
            Assert.Equal(before.Underruns, after.Underruns);
            Assert.Equal(0, after.OutputPeak); // Mute remains outside the effects/bypass path.
        }
        finally { await engine.StopAudioAsync(); }
    }    [Fact]
    public async Task Monitor_failure_does_not_unmute_or_restart_the_processed_output()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        var state = await StartWithoutAsioAsync(engine);
        if (state.Status != AudioStatus.Running) { Assert.NotNull(state.Error); await engine.StopAudioAsync(); return; }
        AudioMeters? meter = null;
        engine.AudioMetersChanged += (_, value) => Volatile.Write(ref meter, value);
        try
        {
            await Task.Delay(700);
            var before = Volatile.Read(ref meter);
            Assert.NotNull(before);
            state = await engine.ConfigureAudioAsync(new(null,null,null,0,true,true,true,"missing-monitor-device"));
            Assert.True(state.Settings.Muted);
            Assert.True(state.Settings.MonitorEnabled);
            Assert.Equal(AudioStatus.Running,state.Status);
            Assert.NotNull(state.MonitorError);
            await Task.Delay(150);
            Assert.True(Volatile.Read(ref meter)!.CaptureFrames > before.CaptureFrames);
            Assert.Equal(0,Volatile.Read(ref meter)!.OutputPeak);
            state = await engine.ConfigureAudioAsync(new(null,null,null,0,true,true,false,null));
            Assert.False(state.Settings.MonitorEnabled);
            Assert.True(state.Settings.Muted);
            Assert.Null(state.MonitorError);
        }
        finally { await engine.StopAudioAsync(); }
    }

    [Fact]
    public async Task Analysis_mapping_and_extended_effects_round_trip_with_the_engine()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        Assert.NotNull(engine.Info.Capabilities);
        Assert.Contains("analysis.v1", engine.Info.Capabilities);

        var snapshot = new AnalysisSnapshot();
        Assert.True(engine.TryReadAnalysis(snapshot));
        Assert.False(snapshot.Live);

        EffectConfig[] effects =
        [
            new EffectConfig { Kind = EffectKind.HighPass, FrequencyHz = 85, Q = 0.707f, SlopeDb = 24 },
            new EffectConfig
            {
                Kind = EffectKind.Equalizer,
                Bands =
                [
                    new EqBand { Shape = EqShape.Bell, FrequencyHz = 350, GainDb = -2.5f, Q = 2.2f, RangeDb = -6, ThresholdDb = -28 },
                    new EqBand { Shape = EqShape.TiltShelf, FrequencyHz = 1200, GainDb = 3, Q = 0.707f },
                    new EqBand { Shape = EqShape.HighCut, FrequencyHz = 16000, Q = 0.707f, SlopeDb = 36 },
                    new EqBand { Shape = EqShape.BandPass, FrequencyHz = 1000, Q = 1.5f, Enabled = false },
                ],
            },
            new EffectConfig { Kind = EffectKind.Gate, ThresholdDb = -42, RangeDb = -24, AttackMs = 5, HoldMs = 60, ReleaseMs = 150 },
            new EffectConfig { Kind = EffectKind.Compressor, ThresholdDb = -18, Ratio = 4, KneeDb = 8, AttackMs = 8, ReleaseMs = 120, GainDb = 3, Mix = 75 },
            new EffectConfig { Kind = EffectKind.Limiter, GainDb = 4, CeilingDb = -1, ReleaseMs = 80 },
        ];
        var state = await engine.SetChainAsync(new(false, effects));
        Assert.Equal(effects, state.Settings.Chain!.Effects);
    }

    [Fact]
    public async Task Listening_volume_changes_mic_monitor_level_without_changing_outgoing_mic()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(UniqueEngine());
        Assert.Contains(ChannelStrips.MixCapability, engine.Info.Capabilities ?? []);

        var beforeAudio = await engine.GetAudioStateAsync();
        // Set a distinct outgoing stream level first, then adjust only MON (listening volume).
        var initial = await engine.SetChannelAsync(new ChannelPatch(ChannelStrips.MicId, Stream: 0.85, Monitor: 1.0));
        Assert.NotNull(initial.Mic);
        Assert.Equal(0.85f, initial.Mic.Stream, 3);
        Assert.Equal(1.0f, initial.Mic.Monitor, 3);

        var lowered = await engine.SetChannelAsync(new ChannelPatch(ChannelStrips.MicId, Monitor: ChannelStrips.MixLevel(35)));
        Assert.NotNull(lowered.Mic);
        Assert.Equal(0.35f, lowered.Mic.Monitor, 3);
        Assert.Equal(0.85f, lowered.Mic.Stream, 3);

        var silentInHeadphones = await engine.SetChannelAsync(new ChannelPatch(ChannelStrips.MicId, Monitor: ChannelStrips.MixLevel(0)));
        Assert.NotNull(silentInHeadphones.Mic);
        Assert.Equal(0.0f, silentInHeadphones.Mic.Monitor, 3);
        Assert.Equal(0.85f, silentInHeadphones.Mic.Stream, 3);

        var afterAudio = await engine.GetAudioStateAsync();
        Assert.Equal(beforeAudio.Settings.GainDb, afterAudio.Settings.GainDb);
        Assert.Equal(beforeAudio.Settings.Muted, afterAudio.Settings.Muted);
    }
}
