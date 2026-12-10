using MicChain.App;
using Xunit;
using static MicChain.App.GainHint;

namespace MicChain.EngineClient.Tests;

public sealed class GainHintTests
{
    private static LevelReading Heard(float speech, float loudest, float? floor = -70) =>
        new(false, 1, 3_000, speech, loudest, floor, null);

    [Fact]
    public void The_band_sits_below_the_ceiling_and_the_ceiling_below_clipping()
    {
        Assert.True(TargetLowDb < TargetDb && TargetDb < TargetHighDb);
        Assert.True(TargetHighDb < LoudestCeilingDb && LoudestCeilingDb < ClipDb);
        Assert.Contains("−18 to −10 dB", BandHelp);
    }

    [Fact]
    public void A_level_in_the_band_is_left_alone()
    {
        var hint = Suggest(Heard(-14, -9));
        Assert.Equal(Verdict.Good, hint.Verdict);
        Assert.Equal(0, hint.ChangeDb);
        Assert.Equal("Your level is good", hint.Title);
        Assert.StartsWith("Your voice peaked around −14 dB, inside the target band.", hint.Detail);
        Assert.False(hint.OffersSoundSettings);
    }

    [Fact]
    public void A_quiet_mic_is_turned_up_toward_the_middle_of_the_band()
    {
        var hint = Suggest(Heard(-30, -22));
        Assert.Equal(Verdict.Raise, hint.Verdict);
        Assert.Equal(16, hint.ChangeDb);
        Assert.Equal("Turn your mic up about 16 dB", hint.Title);
        Assert.Contains("add a Gain effect of +16 dB", hint.Detail);
        Assert.True(hint.OffersSoundSettings);
    }

    [Fact]
    public void Turning_up_never_pushes_the_loudest_peak_past_the_ceiling()
    {
        var hint = Suggest(Heard(-30, -12));
        Assert.Equal(Verdict.Raise, hint.Verdict);
        Assert.Equal(6, hint.ChangeDb);
    }

    [Fact]
    public void Quiet_speech_with_loud_peaks_needs_a_compressor_not_gain()
    {
        var hint = Suggest(Heard(-24, -7));
        Assert.Equal(Verdict.Uneven, hint.Verdict);
        Assert.Equal(0, hint.ChangeDb);
        Assert.Contains("Compressor", hint.Detail);
        Assert.Contains("−7 dB", hint.Detail);
    }

    [Fact]
    public void A_hot_mic_is_turned_down()
    {
        var hint = Suggest(Heard(-5, -2));
        Assert.Equal(Verdict.Lower, hint.Verdict);
        Assert.Equal(-9, hint.ChangeDb);
        Assert.Equal("Turn your mic down about 9 dB", hint.Title);
        Assert.Contains("above the target band", hint.Detail);
    }

    [Fact]
    public void A_level_in_the_band_with_peaks_near_clipping_is_turned_down_a_little()
    {
        var hint = Suggest(Heard(-11, -2));
        Assert.Equal(Verdict.Lower, hint.Verdict);
        Assert.Equal(-4, hint.ChangeDb);
        Assert.Contains("close to clipping", hint.Detail);
    }

    [Fact]
    public void Clipping_is_always_turned_down_and_explains_that_effects_cannot_undo_it()
    {
        var hint = Suggest(Heard(-12, 0));
        Assert.Equal(Verdict.Lower, hint.Verdict);
        Assert.Equal(-6, hint.ChangeDb);
        Assert.Contains("clipped", hint.Detail);
        Assert.DoesNotContain("Compressor", hint.Detail);

        // Even a quiet voice that clips is turned down, with a compressor to bring it back.
        var uneven = Suggest(Heard(-26, -0.1f));
        Assert.Equal(Verdict.Lower, uneven.Verdict);
        Assert.True(uneven.ChangeDb <= -SmallestChangeDb);
        Assert.Contains("Compressor", uneven.Detail);
    }

    [Fact]
    public void Small_changes_are_not_suggested()
    {
        Assert.Equal(Verdict.Good, Suggest(Heard(-17.4f, -10)).Verdict);
        Assert.Equal(Verdict.Good, Suggest(Heard(-10, -6.5f)).Verdict);
        Assert.Equal(Verdict.Raise, Suggest(Heard(-20, -14)).Verdict);
    }

    [Fact]
    public void Too_little_talking_asks_to_try_again()
    {
        var hint = Suggest(new LevelReading(false, 1, 100, null, -40, -60, null));
        Assert.Equal(Verdict.NoSpeech, hint.Verdict);
        Assert.Contains("5 seconds", hint.Detail);
        Assert.True(hint.OffersSoundSettings);
    }

    [Fact]
    public void A_check_that_did_not_finish_says_why()
    {
        var hint = Suggest(new LevelReading(false, 0, 0, null, null, null, "Audio stopped before the check finished."));
        Assert.Equal(Verdict.Failed, hint.Verdict);
        Assert.Equal("Audio stopped before the check finished. Start audio and try again.", hint.Detail);
    }

    [Fact]
    public void A_loud_room_between_words_suggests_noise_suppression()
    {
        Assert.Contains("Between words the room reads −42 dB; Noise suppression", Suggest(Heard(-30, -22, -42)).Detail);
        Assert.Contains("Noise suppression", Suggest(Heard(-14, -9, -40)).Detail);
        // Quiet rooms, and checks with no gaps to measure the room in, say nothing.
        Assert.DoesNotContain("Noise suppression", Suggest(Heard(-14, -9, -65)).Detail);
        Assert.DoesNotContain("Noise suppression", Suggest(Heard(-14, -9, -20)).Detail);
        Assert.DoesNotContain("Noise suppression", Suggest(Heard(-14, -9, null)).Detail);
    }

    [Fact]
    public void The_countdown_runs_from_five_to_one()
    {
        Assert.Equal("Keep talking… 5", Listening(0));
        Assert.Equal("Keep talking… 3", Listening(0.5f));
        Assert.Equal("Keep talking… 1", Listening(0.99f));
        Assert.Equal("Keep talking… 1", Listening(2));
    }

    [Fact]
    public void A_reading_parses_from_the_engine_json()
    {
        var json = """{"measuring":false,"progress":1.0,"voicedMs":3500,"speechPeakDb":-24.0,"loudestDb":-20.0,"floorDb":-55.0,"error":null}""";
        var reading = System.Text.Json.JsonSerializer.Deserialize(json, EngineJsonContext.Default.LevelReading);
        Assert.Equal(new LevelReading(false, 1, 3500, -24, -20, -55, null), reading);
    }
}
