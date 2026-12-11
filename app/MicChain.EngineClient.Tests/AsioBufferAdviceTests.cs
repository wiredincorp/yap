using System.Text.Json;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>The ASIO buffer picker, its step-up suggestion and the dropout watch behind it.</summary>
public sealed class AsioBufferAdviceTests
{
    // What an EVO8-class driver reports at 48 kHz: 16 to 4096 samples, set to 64 in its panel.
    private static readonly AsioBufferState Evo = new(16, 64, 4096, -1, AsioBuffer.Lowest, 16, AsioBuffer.Balanced);

    private static StreamInfo Capture(AsioBufferState? buffer, string? driver = "Audient USB Audio ASIO Driver") =>
        new("{id}", "Mic | Line 1/2 (Audient EVO8)", 48_000, 2, buffer?.Frames ?? 480, 960, 1, true,
            AsioDriver: driver, AsioBuffer: buffer);

    [Fact]
    public void The_picker_names_each_size_and_its_delay()
    {
        var options = AsioBufferAdvice.Options(Evo, 48_000);
        Assert.Equal([AsioBuffer.Lowest, AsioBuffer.Balanced, AsioBuffer.Safe], options.Select(o => o.Value));
        Assert.Equal("Lowest · 16 samples (0.3 ms)", options[0].Label);
        Assert.Equal("Balanced · 64 samples (1.3 ms)", options[1].Label);
        Assert.Equal("Safe · 4096 samples (85.3 ms)", options[2].Label);
    }

    [Fact]
    public void Before_the_driver_is_opened_the_picker_says_what_each_choice_means()
    {
        var options = AsioBufferAdvice.Options(null, 0);
        Assert.Equal("Balanced: as set in its control panel", options[1].Label);
        Assert.Contains("stops audio", AsioBufferAdvice.Trade);
        Assert.Contains("every app", AsioBufferAdvice.Trade);
    }

    [Fact]
    public void The_suggestion_is_one_step_up_and_says_what_it_costs()
    {
        Assert.Equal(
            "The ASIO input is dropping out at Lowest (16 samples (0.3 ms)). One step up, Balanced (64 samples (1.3 ms)), adds 1 ms and should hold.",
            AsioBufferAdvice.Suggestion(Evo, 48_000));
        var safe = Evo with { Choice = AsioBuffer.Safe, Frames = 4096, StepUp = null };
        Assert.Null(AsioBufferAdvice.Suggestion(safe, 48_000));
    }

    [Fact]
    public void A_panel_set_to_the_smallest_size_steps_from_lowest_to_safe()
    {
        // The engine works the step out; the advice follows it.
        var flat = new AsioBufferState(64, 64, 2048, 64, AsioBuffer.Lowest, 64, AsioBuffer.Safe);
        Assert.StartsWith("The ASIO input is dropping out at Lowest (64 samples (1.3 ms)). One step up, Safe (2048 samples (42.7 ms))",
            AsioBufferAdvice.Suggestion(flat, 48_000));
    }

    [Fact]
    public void Only_an_asio_input_with_known_sizes_is_watched()
    {
        Assert.Equal("Audient USB Audio ASIO Driver|Lowest|16", AsioBufferAdvice.StreamKey(Capture(Evo)));
        Assert.Null(AsioBufferAdvice.StreamKey(Capture(Evo, driver: null)));
        Assert.Null(AsioBufferAdvice.StreamKey(Capture(null)));
        Assert.Null(AsioBufferAdvice.StreamKey(null));
    }

    [Fact]
    public void Dropouts_while_the_stream_settles_are_ignored()
    {
        var watch = new AsioDropoutWatch();
        var key = "drv|Lowest|16";
        Assert.False(watch.Observe(key, TimeSpan.Zero, 0));
        Assert.False(watch.Observe(key, TimeSpan.FromSeconds(1), 5));
        Assert.False(watch.Observe(key, TimeSpan.FromSeconds(4), 9));
        Assert.False(watch.GlitchingFor(key));
    }

    [Fact]
    public void Three_dropouts_within_half_a_minute_raise_the_suggestion()
    {
        var watch = new AsioDropoutWatch();
        var key = "drv|Lowest|16";
        watch.Observe(key, TimeSpan.Zero, 0);
        Assert.False(watch.Observe(key, TimeSpan.FromSeconds(10), 1));
        Assert.False(watch.Observe(key, TimeSpan.FromSeconds(20), 2));
        Assert.True(watch.Observe(key, TimeSpan.FromSeconds(30), 3));
        Assert.True(watch.GlitchingFor(key));
        // It stays until the buffer changes.
        Assert.True(watch.Observe(key, TimeSpan.FromMinutes(10), 3));
    }

    [Fact]
    public void Dropouts_spread_thinly_never_add_up()
    {
        var watch = new AsioDropoutWatch();
        var key = "drv|Balanced|64";
        watch.Observe(key, TimeSpan.Zero, 0);
        for (var i = 1; i <= 10; i++)
        {
            Assert.False(watch.Observe(key, TimeSpan.FromSeconds(20 * i), (ulong)i));
        }
    }

    [Fact]
    public void A_new_buffer_starts_over_and_a_reopened_stream_keeps_counting()
    {
        var watch = new AsioDropoutWatch();
        watch.Observe("drv|Lowest|16", TimeSpan.Zero, 0);
        Assert.True(watch.Observe("drv|Lowest|16", TimeSpan.FromSeconds(10), 4));
        // The user stepped up: the new stream's counters begin at zero and it starts clean.
        Assert.False(watch.Observe("drv|Balanced|64", TimeSpan.FromSeconds(11), 0));
        Assert.False(watch.GlitchingFor("drv|Lowest|16"));
        // The same buffer reopened (a reconnect): counters restart, the window carries on.
        Assert.False(watch.Observe("drv|Balanced|64", TimeSpan.FromSeconds(20), 2));
        Assert.False(watch.Observe("drv|Balanced|64", TimeSpan.FromSeconds(21), 0));
        // The reopened stream settles again before its dropouts count...
        Assert.False(watch.Observe("drv|Balanced|64", TimeSpan.FromSeconds(23), 1));
        // ...and then joins the two from before the reopen: three within half a minute.
        Assert.True(watch.Observe("drv|Balanced|64", TimeSpan.FromSeconds(30), 2));
        // Off ASIO: nothing is watched.
        Assert.False(watch.Observe(null, TimeSpan.FromSeconds(40), 9));
    }

    [Fact]
    public void The_engine_state_carries_the_buffer_and_older_settings_default_to_balanced()
    {
        var json = """
            {"deviceId":"{id}","deviceName":"EVO8","sampleRate":48000,"channels":2,"periodFrames":16,"bufferFrames":32,
             "streamLatencyMs":1.2,"nativeFormat":true,"exclusive":false,"asioDriver":"Audient USB Audio ASIO Driver",
             "asioFallback":null,"asioBuffer":{"min":16,"preferred":64,"max":4096,"granularity":-1,"choice":"lowest","frames":16,"stepUp":"balanced"}}
            """;
        var stream = JsonSerializer.Deserialize(json, EngineJsonContext.Default.StreamInfo)!;
        Assert.Equal(Evo, stream.AsioBuffer);

        var settings = JsonSerializer.Deserialize("""{"enabled":true,"gainDb":0,"muted":false,"lowLatency":true}""",
            EngineJsonContext.Default.AudioSettings)!;
        Assert.Equal(AsioBuffer.Balanced, settings.AsioBuffer);

        var configuration = new AudioConfiguration(null, null, null, 0, false, true, AsioBuffer: AsioBuffer.Safe);
        Assert.Contains("\"asioBuffer\":\"safe\"", JsonSerializer.Serialize(configuration, EngineJsonContext.Default.AudioConfiguration));
        var older = new AudioConfiguration(null, null, null, 0, false, true);
        Assert.DoesNotContain("asioBuffer", JsonSerializer.Serialize(older, EngineJsonContext.Default.AudioConfiguration));
    }
}
