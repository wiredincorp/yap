using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>The monitor setting (roadmap L3): its choices, the line that says what it trades, and how it travels.</summary>
public sealed class MonitorTapTests
{
    private static EffectConfig Plugin(string id, string name, bool enabled = true) => new()
    {
        Kind = EffectKind.Plugin,
        Enabled = enabled,
        Plugin = new PluginRef { Id = id, Name = name, Path = "C:/x.vst3", ClassId = "0123456789ABCDEF0123456789ABCDEF" },
    };

    private static EffectConfig Gain => new() { Kind = EffectKind.Gain };

    // At 48 kHz: 480 samples is 10 ms, 96 is 2 ms.
    private static readonly IReadOnlyList<PluginStatus> Plugins =
    [
        new("eq", true, null, 0),
        new("limiter", true, null, 480),
        new("verb", true, null, 96),
        new("off", true, null, 960),
    ];

    private static readonly ChainConfig Chain = new(false,
        [Gain, Plugin("off", "Off plugin", enabled: false), Plugin("eq", "Clean EQ"), Plugin("limiter", "Lookahead Limiter"), Gain, Plugin("verb", "Room")]);

    [Fact]
    public void The_choices_are_listed_in_order_and_anything_unknown_is_the_full_chain()
    {
        Assert.Equal(["All mic effects", "Lower delay", "Mic only"], MonitorTapChoice.Choices.Select(choice => choice.Label));
        foreach (var tap in Enum.GetValues<MonitorTap>())
        {
            Assert.Equal(tap, MonitorTapChoice.At(MonitorTapChoice.IndexOf(tap)));
        }
        Assert.Equal(MonitorTap.FullChain, MonitorTapChoice.At(-1));
        Assert.Equal(MonitorTap.FullChain, MonitorTapChoice.At(7));
    }

    [Fact]
    public void The_first_slow_effect_is_the_first_running_plugin_with_latency()
    {
        var slow = MonitorTapChoice.FirstSlowEffect(Chain, Plugins, 48_000);
        Assert.NotNull(slow);
        Assert.Equal("Lookahead Limiter", slow.Value.Name);
        // It and every effect after it.
        Assert.Equal(12, slow.Value.SkippedMs, 3);
        Assert.Equal(12, MonitorTapChoice.ChainDelayMs(Chain, Plugins, 48_000), 3);

        Assert.Null(MonitorTapChoice.FirstSlowEffect(Chain with { Bypassed = true }, Plugins, 48_000));
        Assert.Null(MonitorTapChoice.FirstSlowEffect(Chain, Plugins, null));
        Assert.Null(MonitorTapChoice.FirstSlowEffect(null, Plugins, 48_000));
        var quarantined = Plugins.Select(status => status with { Quarantined = status.Id == "limiter" }).ToList();
        Assert.Equal("Room", MonitorTapChoice.FirstSlowEffect(Chain, quarantined, 48_000)?.Name);
    }

    [Fact]
    public void Inline_noise_suppression_is_a_slow_effect_and_the_default_mode_is_not()
    {
        var noise = new EffectConfig { Kind = EffectKind.NoiseSuppression };
        var zero = new ChainConfig(false, [Gain, noise, Plugin("verb", "Room")]);
        Assert.Equal("Room", MonitorTapChoice.FirstSlowEffect(zero, Plugins, 48_000)?.Name);

        var inline = zero with { Effects = [Gain, noise with { Inline = true }, Plugin("verb", "Room")] };
        var slow = MonitorTapChoice.FirstSlowEffect(inline, Plugins, 48_000);
        Assert.Equal("Noise suppression", slow?.Name);
        Assert.Equal(22, slow!.Value.SkippedMs, 3);
        Assert.Equal(22, MonitorTapChoice.ChainDelayMs(inline, Plugins, 48_000), 3);
        Assert.Contains("before Noise suppression, about 22 ms sooner", MonitorTapChoice.Describe(MonitorTap.SkipSlow, inline, Plugins, 48_000));
    }

    [Fact]
    public void High_quality_noise_suppression_is_a_slow_effect_with_its_55_ms()
    {
        var noise = new EffectConfig { Kind = EffectKind.NoiseSuppression, HighQuality = true };
        var chain = new ChainConfig(false, [Gain, noise, Plugin("verb", "Room")]);
        var slow = MonitorTapChoice.FirstSlowEffect(chain, Plugins, 48_000);
        Assert.Equal("Noise suppression", slow?.Name);
        Assert.Equal(57, slow!.Value.SkippedMs, 3);
        Assert.Equal(57, MonitorTapChoice.ChainDelayMs(chain, Plugins, 48_000), 3);
        Assert.Contains("before Noise suppression, about 57 ms sooner", MonitorTapChoice.Describe(MonitorTap.SkipSlow, chain, Plugins, 48_000));
    }

    [Fact]
    public void Each_choice_says_what_it_trades_and_that_the_stream_keeps_every_effect()
    {
        Assert.Equal("You hear every effect, with the same delay as your stream. Lower delay skips the first effect that adds delay and everything after it.",
            MonitorTapChoice.Describe(MonitorTap.FullChain, Chain, Plugins, 48_000));
        Assert.Equal("You hear the effects before Lookahead Limiter, about 12 ms sooner. From Lookahead Limiter on, effects are left out of your monitor. Your stream still gets every effect.",
            MonitorTapChoice.Describe(MonitorTap.SkipSlow, Chain, Plugins, 48_000));
        Assert.Equal("You hear your mic without effects, about 12 ms sooner. Your stream still gets every effect.",
            MonitorTapChoice.Describe(MonitorTap.MicOnly, Chain, Plugins, 48_000));

        var quick = new ChainConfig(false, [Gain, Plugin("eq", "Clean EQ")]);
        Assert.Equal("No effect adds delay now, so you hear every effect. When one does, you hear only the effects before it, sooner. Your stream still gets every effect.",
            MonitorTapChoice.Describe(MonitorTap.SkipSlow, quick, Plugins, 48_000));
        Assert.Equal("You hear your mic without effects. No effect adds delay now, so it is no sooner. Your stream still gets every effect.",
            MonitorTapChoice.Describe(MonitorTap.MicOnly, quick, Plugins, 48_000));

        var unnamed = new ChainConfig(false, [Plugin("limiter", " ")]);
        Assert.StartsWith("You hear the effects before Plugin, about 10 ms sooner.",
            MonitorTapChoice.Describe(MonitorTap.SkipSlow, unnamed, Plugins, 48_000));
    }

    [Fact]
    public void The_monitor_tap_is_read_from_the_engine_and_older_engines_mean_the_full_chain()
    {
        var state = System.Text.Json.JsonSerializer.Deserialize("""
            {"status":"running","error":null,"settings":{"enabled":true,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"gainDb":0,"muted":false,"lowLatency":true,"monitorTap":"skipSlow"},"streams":null}
            """, EngineJsonContext.Default.AudioState)!;
        Assert.Equal(MonitorTap.SkipSlow, state.Settings.MonitorTap);

        var older = System.Text.Json.JsonSerializer.Deserialize("""
            {"status":"stopped","error":null,"settings":{"enabled":false,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"gainDb":0,"muted":true,"lowLatency":true},"streams":null}
            """, EngineJsonContext.Default.AudioState)!;
        Assert.Equal(MonitorTap.FullChain, older.Settings.MonitorTap);
    }

    [Fact]
    public void The_monitor_tap_is_sent_only_when_set()
    {
        var without = System.Text.Json.JsonSerializer.Serialize(new AudioConfiguration(null, null, null, 0, false, true),
            EngineJsonContext.Default.AudioConfiguration);
        Assert.DoesNotContain("monitorTap", without);
        var with = System.Text.Json.JsonSerializer.Serialize(new AudioConfiguration(null, null, null, 0, false, true, MonitorTap: MonitorTap.MicOnly),
            EngineJsonContext.Default.AudioConfiguration);
        Assert.Contains("\"monitorTap\":\"micOnly\"", with);
    }
}
