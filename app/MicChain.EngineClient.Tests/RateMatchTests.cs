using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>The cable card's hint when the microphone, the cable and other apps run at different rates.</summary>
public sealed class RateMatchTests
{
    private static Cable VbCable(int into, int received, string suffix = "", bool enabled = true) => new(
        $"VB-Audio Virtual Cable{suffix}",
        new($"vb-in{suffix}", $"CABLE Input (VB-Audio Virtual Cable{suffix})", true, enabled, into, 2),
        new($"vb-out{suffix}", $"CABLE Output (VB-Audio Virtual Cable{suffix})", false, enabled, received, 2),
        CopiesWithoutConverting: false);

    private static Cable Steam(int into, int received) => new(
        "Steam Streaming Microphone",
        new("steam-in", "Speakers (Steam Streaming Microphone)", true, true, into, 2),
        new("steam-out", "Microphone (Steam Streaming Microphone)", false, true, received, 2),
        CopiesWithoutConverting: true);

    private static PassthroughInfo Streams(int mic, int renderRate = 0, bool native = true, int period = 480, string? exclusiveFallback = null) => new(
        new StreamInfo("mic", "Microphone (EVO8)", mic, 2, 96, 960, 0, true),
        new StreamInfo("vb-in", "CABLE Input (VB-Audio Virtual Cable)", renderRate == 0 ? mic : renderRate, 2, period, period * 2, 0, native,
            ExclusiveFallback: exclusiveFallback),
        mic, 480);

    [Fact]
    public void Matching_rates_need_no_hint()
    {
        var cable = VbCable(48_000, 48_000);
        Assert.Null(RateMatch.Evaluate(Streams(48_000), true, cable, [cable]));
    }

    [Fact]
    public void No_hint_without_streams_or_a_cable()
    {
        var cable = VbCable(48_000, 48_000);
        Assert.Null(RateMatch.Evaluate(null, true, cable, [cable]));
        Assert.Null(RateMatch.Evaluate(Streams(44_100), true, null, [cable]));
    }

    [Fact]
    public void Unknown_rates_give_no_hint()
    {
        var cable = VbCable(0, 0);
        Assert.Null(RateMatch.Evaluate(Streams(44_100), true, cable, [cable]));
        Assert.Null(RateMatch.Evaluate(Streams(0), true, VbCable(48_000, 48_000), []));
    }

    [Fact]
    public void A_microphone_at_another_rate_names_the_conversion_into_the_cable_and_its_cost()
    {
        var cable = VbCable(48_000, 48_000);
        var hint = RateMatch.Evaluate(Streams(44_100, 48_000, native: false, period: 480), lowLatency: true, cable, [cable]);

        Assert.NotNull(hint);
        Assert.Equal("Microphone 44.1 kHz → VB-Audio Virtual Cable 48 kHz → other apps receive 48 kHz", hint.Chain);
        Assert.Contains("Windows converts 44.1 kHz to 48 kHz", hint.Cost);
        Assert.Contains("waits 10 ms per block", hint.Cost);
        Assert.Contains("adds a little delay and costs some quality", hint.Cost);
        // The microphone is the only part not at 48 kHz.
        Assert.Contains("set Microphone (EVO8) to 48 kHz", hint.Advice);
        Assert.DoesNotContain("CABLE", hint.Advice);
        Assert.Contains("yap does not change Windows formats itself", hint.Advice);
        Assert.Null(hint.Switch);
    }

    [Fact]
    public void The_buffer_cost_is_named_only_when_yap_asks_for_short_buffers()
    {
        var cable = VbCable(48_000, 48_000);
        var hint = RateMatch.Evaluate(Streams(44_100, 48_000, native: false), lowLatency: false, cable, [cable]);
        Assert.NotNull(hint);
        Assert.DoesNotContain("per block", hint.Cost);
    }

    [Fact]
    public void Turned_down_exclusive_mode_is_explained()
    {
        var cable = VbCable(48_000, 48_000);
        var hint = RateMatch.Evaluate(Streams(96_000, 48_000, native: false, exclusiveFallback: "the input runs at 96000 Hz"), false, cable, [cable]);
        Assert.NotNull(hint);
        Assert.Contains("why yap's output does not run in exclusive mode", hint.Cost);
    }

    [Fact]
    public void A_cable_converting_between_its_sides_is_named()
    {
        var cable = VbCable(48_000, 44_100);
        var hint = RateMatch.Evaluate(Streams(48_000), true, cable, [cable]);

        Assert.NotNull(hint);
        Assert.Equal("Microphone 48 kHz → VB-Audio Virtual Cable 48 kHz → other apps receive 44.1 kHz", hint.Chain);
        Assert.DoesNotContain("Windows converts", hint.Cost);
        Assert.Contains("converts again, from 48 kHz to 44.1 kHz, between its two sides", hint.Cost);
        Assert.Contains("set CABLE Output (VB-Audio Virtual Cable) to 48 kHz", hint.Advice);
    }

    [Fact]
    public void Every_step_away_from_48_kHz_is_listed()
    {
        var cable = VbCable(44_100, 96_000);
        var hint = RateMatch.Evaluate(Streams(96_000), true, cable, [cable]);
        Assert.NotNull(hint);
        Assert.Contains("set Microphone (EVO8), CABLE Input (VB-Audio Virtual Cable) and CABLE Output (VB-Audio Virtual Cable) to 48 kHz", hint.Advice);
    }

    [Fact]
    public void A_steam_cable_leaves_its_two_sides_to_the_match_formats_check()
    {
        var cable = Steam(48_000, 44_100);
        Assert.Null(RateMatch.Evaluate(Streams(48_000), true, cable, [cable]));
        var hint = RateMatch.Evaluate(Streams(44_100, 48_000, native: false), true, cable, [cable]);
        Assert.NotNull(hint);
        Assert.DoesNotContain("between its two sides", hint.Cost);
    }

    [Fact]
    public void Another_cable_already_at_the_microphones_rate_is_offered()
    {
        var current = VbCable(48_000, 48_000);
        var matching = VbCable(44_100, 44_100, " B");
        var halfMatching = VbCable(44_100, 48_000, " C");
        var turnedOff = VbCable(44_100, 44_100, " D", enabled: false);
        var hint = RateMatch.Evaluate(Streams(44_100, 48_000, native: false), true, current, [current, halfMatching, turnedOff, matching]);
        Assert.NotNull(hint);
        Assert.Same(matching, hint.Switch);
    }

    [Fact]
    public void The_key_changes_with_the_rates_and_the_cable_so_a_hidden_hint_returns()
    {
        var cable = VbCable(48_000, 48_000);
        var other = VbCable(48_000, 48_000, " B");
        var first = RateMatch.Evaluate(Streams(44_100, 48_000, native: false), true, cable, [cable])!;
        var same = RateMatch.Evaluate(Streams(44_100, 48_000, native: false), false, cable, [cable])!;
        var otherRate = RateMatch.Evaluate(Streams(96_000, 48_000, native: false), true, cable, [cable])!;
        var otherCable = RateMatch.Evaluate(Streams(44_100, 48_000, native: false), true, other, [other])!;
        Assert.Equal(first.Key, same.Key);
        Assert.NotEqual(first.Key, otherRate.Key);
        Assert.NotEqual(first.Key, otherCable.Key);
    }

    [Fact]
    public void Action_summary_gives_one_line_guidance_without_em_dashes()
    {
        var cable = VbCable(48_000, 48_000);
        var single = RateMatch.Evaluate(Streams(96_000, 48_000, native: false), true, cable, [cable])!;
        Assert.Equal("Set Microphone (EVO8) to 48 kHz in Windows sound settings to avoid resampling delay.", single.Summary);
        Assert.DoesNotContain("\u2014", single.Summary);

        var multi = RateMatch.Evaluate(Streams(96_000, 44_100, native: false), true, VbCable(44_100, 96_000), [])!;
        Assert.Equal("Set your mic and VB-Audio Virtual Cable to 48 kHz in Windows sound settings to avoid resampling delay.", multi.Summary);

        var matching = VbCable(96_000, 96_000, " B");
        var withSwitch = RateMatch.Evaluate(Streams(96_000, 48_000, native: false), true, cable, [cable, matching])!;
        Assert.Equal("Switch to VB-Audio Virtual Cable B (96 kHz), or set Microphone (EVO8) to 48 kHz in Windows sound settings.", withSwitch.Summary);
    }

    [Theory]
    [InlineData(44_100, "44.1 kHz")]
    [InlineData(48_000, "48 kHz")]
    [InlineData(88_200, "88.2 kHz")]
    [InlineData(192_000, "192 kHz")]
    public void Rates_read_in_kilohertz(int hz, string text) => Assert.Equal(text, RateMatch.Rate(hz));

    [Fact]
    public void Older_ui_files_load_without_a_hidden_hint()
    {
        var path = Path.Combine(Path.GetTempPath(), $"yap-ui-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{"Theme":"Dark","CableHintDismissed":true}""");
            var loaded = UiPreferences.Load(path, acrylicSupported: false);
            Assert.Null(loaded.RateHintDismissed);
            Assert.True(loaded.CableHintDismissed);
        }
        finally { File.Delete(path); }
    }
}
