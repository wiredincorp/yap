using System.Diagnostics;
using MicChain.App;
using Xunit;
using Xunit.Abstractions;

namespace MicChain.EngineClient.Tests;

public sealed class ResponseBenchTests(ITestOutputHelper output)
{
    [Fact]
    public void Measure_optimized_effect_response()
    {
        var eq = new EffectConfig
        {
            Kind = EffectKind.Equalizer,
            Enabled = true,
            Bands =
            [
                new EqBand { Shape = EqShape.LowCut, FrequencyHz = 80, SlopeDb = 24, Q = 0.707f },
                new EqBand { Shape = EqShape.LowShelf, FrequencyHz = 120, GainDb = 2, Q = 0.707f, RangeDb = -6, ThresholdDb = -30 },
                new EqBand { Shape = EqShape.Bell, FrequencyHz = 250, GainDb = -3, Q = 2.2f, RangeDb = -6, ThresholdDb = -30 },
                new EqBand { Shape = EqShape.Bell, FrequencyHz = 900, GainDb = 1.5f, Q = 1.4f },
                new EqBand { Shape = EqShape.Bell, FrequencyHz = 2800, GainDb = 3, Q = 1.8f, RangeDb = -6, ThresholdDb = -30 },
                new EqBand { Shape = EqShape.Bell, FrequencyHz = 6200, GainDb = -2.5f, Q = 4.5f, RangeDb = -6, ThresholdDb = -30 },
                new EqBand { Shape = EqShape.HighShelf, FrequencyHz = 10000, GainDb = 2.5f, Q = 0.707f },
                new EqBand { Shape = EqShape.HighCut, FrequencyHz = 16000, SlopeDb = 18, Q = 0.707f },
            ],
        };
        float[] deltas = [0, -2.5f, -3.1f, 0, -1.8f, -4.0f, 0, 0];
        const double rate = 48000;
        const double maxHz = 20000;
        const int steps = 240;

        var phi241 = new double[steps + 1];
        var out241 = new double[steps + 1];
        EffectResponse.BuildPhiGrid(20, maxHz, rate, phi241);

        var phi161 = new double[161];
        var out161 = new double[161];
        EffectResponse.BuildPhiGrid(20, maxHz, rate, phi161);

        // Verify exact mathematical equivalence between batch and single-point APIs.
        EffectResponse.EvaluateFrequencyCurve(eq, phi241, rate, out241, deltas);
        for (var i = 0; i <= steps; i++)
        {
            var hz = EffectResponse.FromSlider(i / (double)steps, 20, maxHz, true);
            var single = EffectResponse.FrequencyDb(eq, hz, rate, deltas);
            Assert.True(Math.Abs(out241[i] - single) < 1e-9, $"mismatch at {i}: {out241[i]} vs {single}");
        }

        double sink = 0;

        void Bench(string name, int iters, Action action)
        {
            for (var i = 0; i < Math.Max(20, iters / 10); i++) action();
            var sw = Stopwatch.StartNew();
            for (var i = 0; i < iters; i++) action();
            sw.Stop();
            var us = sw.Elapsed.TotalMicroseconds / iters;
            output.WriteLine($"{name,-45} {us,10:F3} us/iter");
        }

        // 1. Static 8-band EQ curve (241 points) using batch EvaluateFrequencyCurve
        Bench("csharp_eq_8band_241pts_batch", 50000, () =>
        {
            EffectResponse.EvaluateFrequencyCurve(eq, phi241, rate, out241);
            sink += out241[120];
        });

        // 2. Live dynamic 8-band EQ curve (161 points, called at 30 Hz)
        Bench("csharp_eq_8band_dynamic_161pts_batch", 50000, () =>
        {
            EffectResponse.EvaluateFrequencyCurve(eq, phi161, rate, out161, deltas);
            sink += out161[80];
        });

        // 3. Single selected band area + range curve (241 pts x 2)
        var sel = eq.Bands[2];
        var out241b = new double[steps + 1];
        Bench("csharp_selected_band_241pts_x2_batch", 50000, () =>
        {
            EffectResponse.EvaluateBandCurve(sel, phi241, rate, out241);
            EffectResponse.EvaluateBandCurve(sel, phi241, rate, out241b, sel.RangeDb);
            sink += out241[100] + out241b[100];
        });

        // 4. AnalysisSnapshot.BinFrequency x 256 (LUT)
        Bench("csharp_spectrum_bin_freq_256", 200000, () =>
        {
            double s = 0;
            for (var i = 0; i < AnalysisSnapshot.Bins; i++)
            {
                s += AnalysisSnapshot.BinFrequency(i);
            }
            sink += s;
        });

        Assert.True(double.IsFinite(sink));
    }
}
