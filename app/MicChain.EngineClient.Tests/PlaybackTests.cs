using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public class PlaybackTests
{
    private static float[] Spectrum(params int[] midi)
    {
        var bins = Enumerable.Repeat(AnalysisSnapshot.FloorDb, AnalysisSnapshot.Bins).ToArray();
        foreach (var note in midi)
        {
            var hz = 440 * Math.Pow(2, (note - 69) / 12.0);
            for (var i = 0; i < bins.Length; i++)
            {
                var offset = 12 * Math.Log2(AnalysisSnapshot.BinFrequency(i) / hz);
                bins[i] = Math.Max(bins[i], (float)(-30 - offset * offset * 30));
            }
        }
        return bins;
    }

    [Theory]
    [InlineData(60, 64, 67, "C major")]
    [InlineData(57, 60, 64, "A minor")]
    [InlineData(66, 70, 73, "F♯ major")]
    public void NeedsSustainedEvidenceAndClearsOnSilence(int root, int third, int fifth, string expected)
    {
        var detector = new PlaybackKey();
        Assert.Equal(PlaybackKeyState.Silent, detector.State);
        var chord = Spectrum(root, third, fifth);
        detector.Observe(chord, 0);
        Assert.Null(detector.Estimate);
        Assert.Equal(PlaybackKeyState.Gathering, detector.State);
        for (var i = 1; i <= 80; i++) { detector.Observe(chord, i * 33); }
        Assert.Equal(expected, detector.Estimate);
        Assert.Equal(PlaybackKeyState.Detected, detector.State);
        detector.Observe(Spectrum(), 2700);
        Assert.True(detector.Silent);
        Assert.Null(detector.Estimate);
        Assert.Equal(PlaybackKeyState.Silent, detector.State);
    }

    [Fact]
    public void WorksWithRealTickCountAndHoldsAcrossBriefNonTonalHits()
    {
        var detector = new PlaybackKey();
        var chord = Spectrum(60, 64, 67);
        var noise = Enumerable.Repeat(-25f, AnalysisSnapshot.Bins).ToArray();
        const long start = 900_000_000L;

        for (var i = 0; i <= 80; i++) { detector.Observe(chord, start + i * 33); }
        Assert.Equal("C major", detector.Estimate);
        Assert.Equal(PlaybackKeyState.Detected, detector.State);

        // A brief percussion hit (< 500 ms) should not drop the active estimate.
        var afterChord = start + 80 * 33;
        detector.Observe(noise, afterChord + 100);
        Assert.Equal("C major", detector.Estimate);
        Assert.Equal(PlaybackKeyState.Detected, detector.State);

        // Sustained non-tonal audio (> 500 ms) clears the estimate into Insufficient.
        detector.Observe(noise, afterChord + 600);
        Assert.False(detector.Silent);
        Assert.Null(detector.Estimate);
        Assert.Equal(PlaybackKeyState.Insufficient, detector.State);
    }

    [Fact]
    public void WithholdsKeyForSinglePitchNoiseAndStaleFrames()
    {
        var detector = new PlaybackKey();
        foreach (var bins in new[] { Spectrum(69), Spectrum(60, 67), Enumerable.Repeat(-25f, AnalysisSnapshot.Bins).ToArray() })
        {
            detector.Clear();
            for (var i = 0; i < 100; i++) { detector.Observe(bins, i * 33); }
            Assert.False(detector.Silent);
            Assert.Null(detector.Estimate);
            Assert.Equal(PlaybackKeyState.Insufficient, detector.State);
        }
        var chord = Spectrum(60, 64, 67);
        for (var i = 0; i < 100; i++) { detector.Observe(chord, i * 33); }
        Assert.NotNull(detector.Estimate);
        detector.Observe(chord, 5000);
        Assert.Null(detector.Estimate);
        Assert.Equal(PlaybackKeyState.Gathering, detector.State);
    }

    [Fact]
    public void QuickEqLeavesOtherEffectsAndDetailedSettingsIntact()
    {
        Assert.Equal(5, PlaybackEq.Controls.Count);
        var custom = new EffectConfig { Kind = EffectKind.Equalizer, Bands = [new() { FrequencyHz = 300 }] };
        var empty = custom with { Bands = [] };
        Assert.Equal(-1, PlaybackEq.Find([custom, new() { Kind = EffectKind.Equalizer }]));
        Assert.Equal(0, PlaybackEq.FindEditable([custom]));
        Assert.True(PlaybackEq.HasCustomEq([custom]));
        Assert.Equal(1, PlaybackEq.Find([custom, empty]));
        Assert.False(PlaybackEq.HasCustomEq([custom, empty]));
        Assert.Equal(-1, PlaybackEq.FindEditable([new() { Kind = EffectKind.Gain, GainDb = 2 }]));

        var quick = PlaybackEq.Adjust(null, 0, 4);
        Assert.Equal(5, quick.Bands!.Count);
        Assert.True(PlaybackEq.HasAdjustment(quick));
        Assert.Equal(2, PlaybackEq.Find([custom, empty, quick]));
        Assert.Equal(2, PlaybackEq.FindEditable([custom, empty, quick]));

        var detailed = quick with { Enabled = false, Mix = 0.6f, Bands = [quick.Bands[0] with { Q = 2 }, .. quick.Bands.Skip(1), new() { GainDb = 9 }] };
        var edited = PlaybackEq.Adjust(detailed, 2, -2);
        Assert.False(edited.Enabled);
        Assert.Equal(detailed.Mix, edited.Mix);
        Assert.Equal(2, edited.Bands![0].Q);
        Assert.Equal(4, edited.Bands[0].GainDb);
        Assert.Equal(-2, edited.Bands[2].GainDb);
        Assert.Equal(0, detailed.Bands![2].GainDb);

        var reset = PlaybackEq.Adjust(edited, null, 0);
        Assert.False(PlaybackEq.HasAdjustment(reset));
        Assert.All(reset.Bands!.Take(5), b => Assert.Equal(0, b.GainDb));
        Assert.Equal(9, reset.Bands![5].GainDb);
    }
}
