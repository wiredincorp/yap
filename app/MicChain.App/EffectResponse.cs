using System.Globalization;
using System.Runtime.CompilerServices;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Analytical previews of the built-in Rust DSP, matching chain.rs.</summary>
public static class EffectResponse
{
    private static readonly double InvSqrt2 = 1.0 / Math.Sqrt(2.0);
    private static readonly string[] PitchNames = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

    /// <summary>
    /// Precomputed quadratic coefficients for a biquad's exact magnitude-squared
    /// response as a function of <c>phi = sin²(phase / 2)</c>:
    /// <c>|H(e^jw)|² = (Ab + phi*(Bb + phi*Cb)) / (Aa + phi*(Ba + phi*Ca))</c>.
    /// </summary>
    private readonly struct BiquadMagSq
    {
        public readonly double Ab, Bb, Cb;
        public readonly double Aa, Ba, Ca;
        /// <summary>The raw coefficients, for the complex response a partly wet blend needs.</summary>
        private readonly double _b0, _b1, _b2, _a0, _a1, _a2;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public BiquadMagSq(double b0, double b1, double b2, double a0, double a1, double a2)
        {
            (_b0, _b1, _b2, _a0, _a1, _a2) = (b0, b1, b2, a0, a1, a2);
            var sb = b0 + b1 + b2;
            Ab = sb * sb;
            Bb = -4.0 * (b0 * b1 + 4.0 * b0 * b2 + b1 * b2);
            Cb = 16.0 * b0 * b2;

            var sa = a0 + a1 + a2;
            Aa = sa * sa;
            Ba = -4.0 * (a0 * a1 + 4.0 * a0 * a2 + a1 * a2);
            Ca = 16.0 * a0 * a2;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public double Ratio(double phi)
        {
            var num = Ab + phi * (Bb + phi * Cb);
            var den = Aa + phi * (Ba + phi * Ca);
            return Math.Max(num, 1e-24) / Math.Max(den, 1e-24);
        }

        /// <summary><c>H(e^jw)</c> from <c>cos w</c> and <c>sin w</c>.</summary>
        public System.Numerics.Complex Response(double cos, double sin)
        {
            // z^-1 = cos w - j sin w; z^-2 = cos 2w - j sin 2w.
            var cos2 = 2 * cos * cos - 1;
            var sin2 = 2 * sin * cos;
            var num = new System.Numerics.Complex(_b0 + _b1 * cos + _b2 * cos2, -(_b1 * sin + _b2 * sin2));
            var den = new System.Numerics.Complex(_a0 + _a1 * cos + _a2 * cos2, -(_a1 * sin + _a2 * sin2));
            return den.Magnitude < 1e-24 ? System.Numerics.Complex.One : num / den;
        }
    }

    /// <summary>The effect's amount as a wet share, 0 to 1. The compressor applies its own.</summary>
    private static double Wet(EffectConfig effect) =>
        effect.Kind == EffectKind.Compressor ? 1 : Math.Clamp(effect.Mix / 100.0, 0.0, 1.0);

    /// <summary>Level of <c>(1 - wet) + wet * gain</c> in dB, for a real gain.</summary>
    private static double BlendDb(double wet, double gainDb) =>
        wet >= 1 ? gainDb : 20.0 * Math.Log10(Math.Max(1 - wet + wet * Math.Pow(10, gainDb / 20.0), 1e-6));

    /// <summary>
    /// Level of the filter blended with the untouched input, <c>|(1 - wet) + wet * H|</c>
    /// in dB: the phase of <c>H</c> matters, so this cannot come from magnitudes.
    /// </summary>
    private static double BlendDb(ReadOnlySpan<BiquadMagSq> sections, double phi, double wet)
    {
        var cos = 1 - 2 * phi;
        var sin = Math.Sqrt(Math.Max(0, 1 - cos * cos));
        var h = System.Numerics.Complex.One;
        foreach (var section in sections) { h *= section.Response(cos, sin); }
        var blended = (1 - wet) + wet * h;
        return 20.0 * Math.Log10(Math.Max(blended.Magnitude, 1e-24));
    }

    /// <summary>
    /// Precomputes <c>phi[i] = sin²(pi * hz[i] / sampleRate)</c> across a log-spaced
    /// plot grid from <paramref name="minHz"/> to <paramref name="maxHz"/>.
    /// </summary>
    public static void BuildPhiGrid(double minHz, double maxHz, double sampleRate, Span<double> phiOut)
    {
        var count = phiOut.Length;
        if (count == 0) { return; }
        var steps = Math.Max(1, count - 1);
        var ratio = maxHz / minHz;
        var nyquist = sampleRate * 0.5;
        var piOverRate = Math.PI / sampleRate;
        for (var i = 0; i < count; i++)
        {
            var hz = minHz * Math.Pow(ratio, i / (double)steps);
            var clamped = Math.Clamp(hz, 0, nyquist);
            var s = Math.Sin(clamped * piOverRate);
            phiOut[i] = s * s;
        }
    }

    /// <summary>
    /// Evaluates <see cref="FrequencyDb(EffectConfig, double, double, ReadOnlySpan{float})"/>
    /// across an entire precomputed <paramref name="phiGrid"/> in one zero-allocation pass.
    /// Filter coefficients are designed once per band instead of once per pixel.
    /// </summary>
    public static void EvaluateFrequencyCurve(
        EffectConfig effect,
        ReadOnlySpan<double> phiGrid,
        double sampleRate,
        Span<double> outDb,
        ReadOnlySpan<float> bandDeltas = default)
    {
        var count = phiGrid.Length;
        if (count == 0) { return; }
        if (!effect.Enabled)
        {
            outDb[..count].Clear();
            return;
        }
        var wet = Wet(effect);
        if (effect.Kind == EffectKind.Gain)
        {
            outDb[..count].Fill(BlendDb(wet, effect.GainDb));
            return;
        }

        // Max 8 bands * 4 biquads per band = 32 sections.
        Span<BiquadMagSq> sections = stackalloc BiquadMagSq[32];
        var sectionCount = 0;

        if (effect.Kind == EffectKind.HighPass)
        {
            AppendBandSections(EqShape.LowCut, effect.FrequencyHz, 0, effect.Q, sampleRate, effect.SlopeDb, sections, ref sectionCount);
        }
        else if (effect.Kind == EffectKind.Equalizer)
        {
            var bands = effect.EffectiveBands();
            for (var i = 0; i < bands.Count; i++)
            {
                var band = bands[i];
                if (!band.Enabled) { continue; }
                var delta = i < bandDeltas.Length && band.IsDynamic ? bandDeltas[i] : 0.0;
                var gain = delta != 0 && band.CanBeDynamic
                    ? Math.Clamp(band.GainDb + delta, -36.0, 36.0)
                    : band.GainDb;
                AppendBandSections(band.Shape, band.FrequencyHz, gain, band.Q, sampleRate, band.SlopeDb, sections, ref sectionCount);
            }
        }
        else
        {
            outDb[..count].Clear();
            return;
        }

        if (wet < 1)
        {
            for (var i = 0; i < count; i++) { outDb[i] = BlendDb(sections[..sectionCount], phiGrid[i], wet); }
            return;
        }
        EvaluateSections(sections[..sectionCount], phiGrid, outDb);
    }

    /// <summary>
    /// Evaluates a single EQ band across a precomputed <paramref name="phiGrid"/> in one
    /// zero-allocation pass.
    /// </summary>
    public static void EvaluateBandCurve(
        EqBand band,
        ReadOnlySpan<double> phiGrid,
        double sampleRate,
        Span<double> outDb,
        double gainDeltaDb = 0)
    {
        var count = phiGrid.Length;
        if (count == 0) { return; }
        Span<BiquadMagSq> sections = stackalloc BiquadMagSq[4];
        var sectionCount = 0;
        var gain = gainDeltaDb != 0 && band.CanBeDynamic
            ? Math.Clamp(band.GainDb + gainDeltaDb, -36.0, 36.0)
            : band.GainDb;
        AppendBandSections(band.Shape, band.FrequencyHz, gain, band.Q, sampleRate, band.SlopeDb, sections, ref sectionCount);
        EvaluateSections(sections[..sectionCount], phiGrid, outDb);
    }

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static void EvaluateSections(ReadOnlySpan<BiquadMagSq> sections, ReadOnlySpan<double> phiGrid, Span<double> outDb)
    {
        var count = phiGrid.Length;
        var n = sections.Length;
        if (n == 0)
        {
            outDb[..count].Clear();
            return;
        }
        if (n == 1)
        {
            var s0 = sections[0];
            for (var i = 0; i < count; i++)
            {
                outDb[i] = 10.0 * Math.Log10(s0.Ratio(phiGrid[i]));
            }
            return;
        }

        for (var i = 0; i < count; i++)
        {
            var phi = phiGrid[i];
            double prod = 1.0;
            for (var s = 0; s < n; s++)
            {
                prod *= sections[s].Ratio(phi);
            }
            outDb[i] = 10.0 * Math.Log10(Math.Max(prod, 1e-48));
        }
    }

    public static double FrequencyDb(EffectConfig effect, double hz, double sampleRate) =>
        FrequencyDb(effect, hz, sampleRate, ReadOnlySpan<float>.Empty);

    public static double FrequencyDb(EffectConfig effect, double hz, double sampleRate, ReadOnlySpan<float> bandDeltas)
    {
        if (!effect.Enabled) { return 0; }
        var wet = Wet(effect);
        switch (effect.Kind)
        {
            case EffectKind.Gain: return BlendDb(wet, effect.GainDb);
            case EffectKind.HighPass when wet >= 1: return BandDb(EqShape.LowCut, effect.FrequencyHz, 0, effect.Q, hz, sampleRate, effect.SlopeDb);
            case EffectKind.HighPass:
            {
                Span<BiquadMagSq> sections = stackalloc BiquadMagSq[4];
                var count = 0;
                AppendBandSections(EqShape.LowCut, effect.FrequencyHz, 0, effect.Q, sampleRate, effect.SlopeDb, sections, ref count);
                return BlendDb(sections[..count], PhiOf(hz, sampleRate), wet);
            }
            case EffectKind.Equalizer:
            {
                var bands = effect.EffectiveBands();
                var phi = PhiOf(hz, sampleRate);
                Span<BiquadMagSq> sections = stackalloc BiquadMagSq[32];
                var count = 0;
                for (var i = 0; i < bands.Count; i++)
                {
                    var band = bands[i];
                    if (!band.Enabled) { continue; }
                    var delta = i < bandDeltas.Length && band.IsDynamic ? bandDeltas[i] : 0.0;
                    var gain = delta != 0 && band.CanBeDynamic
                        ? Math.Clamp(band.GainDb + delta, -36.0, 36.0)
                        : band.GainDb;
                    AppendBandSections(band.Shape, band.FrequencyHz, gain, band.Q, sampleRate, band.SlopeDb, sections, ref count);
                }
                if (count == 0) { return 0; }
                if (wet < 1) { return BlendDb(sections[..count], phi, wet); }
                double prod = 1.0;
                for (var s = 0; s < count; s++) { prod *= sections[s].Ratio(phi); }
                return 10.0 * Math.Log10(Math.Max(prod, 1e-48));
            }
            default: return 0;
        }
    }

    public static double BandDb(EqBand band, double hz, double sampleRate, double gainDeltaDb = 0)
    {
        var gain = gainDeltaDb != 0 && band.CanBeDynamic
            ? Math.Clamp(band.GainDb + gainDeltaDb, -36.0, 36.0)
            : band.GainDb;
        return BandDb(band.Shape, band.FrequencyHz, gain, band.Q, hz, sampleRate, band.SlopeDb);
    }

    public static double BandDb(EqShape shape, double frequencyHz, double gainDb, double q, double hz, double sampleRate, double slopeDb = 12)
    {
        // Same Cascade::design and RBJ equations as chain.rs. The UI does no DSP.
        var phi = PhiOf(hz, sampleRate);
        Span<BiquadMagSq> sections = stackalloc BiquadMagSq[4];
        var count = 0;
        AppendBandSections(shape, frequencyHz, gainDb, q, sampleRate, slopeDb, sections, ref count);
        if (count == 0) { return 0; }
        double prod = 1.0;
        for (var s = 0; s < count; s++) { prod *= sections[s].Ratio(phi); }
        return 10.0 * Math.Log10(Math.Max(prod, 1e-48));
    }

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static double PhiOf(double hz, double sampleRate)
    {
        var clamped = Math.Clamp(hz, 0, sampleRate * 0.5);
        var s = Math.Sin(Math.PI * clamped / sampleRate);
        return s * s;
    }

    private static void AppendBandSections(
        EqShape shape,
        double frequencyHz,
        double gainDb,
        double q,
        double sampleRate,
        double slopeDb,
        Span<BiquadMagSq> dst,
        ref int count)
    {
        if (shape is EqShape.LowCut or EqShape.HighCut)
        {
            var highPass = shape == EqShape.LowCut;
            var order = Math.Clamp((int)Math.Round(slopeDb / 6.0), 1, 8);
            var omega = 2 * Math.PI * Math.Min(frequencyHz, sampleRate * 0.45) / sampleRate;
            if ((order & 1) == 1)
            {
                var k = Math.Tan(omega * 0.5);
                var inv = 1.0 / (1.0 + k);
                var (b0, b1) = highPass ? (inv, -inv) : (k * inv, k * inv);
                var a1 = (k - 1.0) * inv;
                dst[count++] = new BiquadMagSq(b0, b1, 0, 1, a1, 0);
            }
            var pairs = order / 2;
            if (pairs > 0)
            {
                var (sin, cos) = Math.SinCos(omega);
                for (var k = 0; k < pairs; k++)
                {
                    var theta = (order & 1) == 0
                        ? (2 * k + 1) * Math.PI / (2 * order)
                        : (k + 1) * Math.PI / order;
                    var sectionQ = 1.0 / (2.0 * Math.Cos(theta));
                    if (k + 1 == pairs)
                    {
                        sectionQ *= q / InvSqrt2;
                    }
                    var alpha = sin / (2.0 * sectionQ);
                    dst[count++] = highPass
                        ? new BiquadMagSq((1 + cos) * 0.5, -(1 + cos), (1 + cos) * 0.5, 1 + alpha, -2 * cos, 1 - alpha)
                        : new BiquadMagSq((1 - cos) * 0.5, 1 - cos, (1 - cos) * 0.5, 1 + alpha, -2 * cos, 1 - alpha);
                }
            }
            return;
        }
        if (shape == EqShape.TiltShelf)
        {
            var omega = 2 * Math.PI * Math.Min(frequencyHz, sampleRate * 0.45) / sampleRate;
            var (sin, cos) = Math.SinCos(omega);
            var alpha = sin / (2.0 * q);
            dst[count++] = BuildBiquad(EqShape.LowShelf, cos, alpha, -gainDb * 0.5);
            dst[count++] = BuildBiquad(EqShape.HighShelf, cos, alpha, gainDb * 0.5);
            return;
        }
        {
            var omega = 2 * Math.PI * Math.Min(frequencyHz, sampleRate * 0.45) / sampleRate;
            var (sin, cos) = Math.SinCos(omega);
            var alpha = sin / (2.0 * q);
            dst[count++] = BuildBiquad(shape, cos, alpha, gainDb);
        }
    }

    private static BiquadMagSq BuildBiquad(EqShape shape, double cos, double alpha, double gainDb)
    {
        switch (shape)
        {
            case EqShape.Notch:
                return new BiquadMagSq(1, -2 * cos, 1, 1 + alpha, -2 * cos, 1 - alpha);
            case EqShape.BandPass:
                return new BiquadMagSq(alpha, 0, -alpha, 1 + alpha, -2 * cos, 1 - alpha);
            case EqShape.LowCut:
                return new BiquadMagSq((1 + cos) * 0.5, -(1 + cos), (1 + cos) * 0.5, 1 + alpha, -2 * cos, 1 - alpha);
            case EqShape.HighCut:
                return new BiquadMagSq((1 - cos) * 0.5, 1 - cos, (1 - cos) * 0.5, 1 + alpha, -2 * cos, 1 - alpha);
            case EqShape.LowShelf:
            {
                var a = Math.Pow(10, gainDb / 40.0);
                var shelf = 2 * Math.Sqrt(a) * alpha;
                var ap1 = a + 1;
                var am1 = a - 1;
                return new BiquadMagSq(
                    a * (ap1 - am1 * cos + shelf), 2 * a * (am1 - ap1 * cos), a * (ap1 - am1 * cos - shelf),
                    ap1 + am1 * cos + shelf, -2 * (am1 + ap1 * cos), ap1 + am1 * cos - shelf);
            }
            case EqShape.HighShelf:
            {
                var a = Math.Pow(10, gainDb / 40.0);
                var shelf = 2 * Math.Sqrt(a) * alpha;
                var ap1 = a + 1;
                var am1 = a - 1;
                return new BiquadMagSq(
                    a * (ap1 + am1 * cos + shelf), -2 * a * (am1 + ap1 * cos), a * (ap1 + am1 * cos - shelf),
                    ap1 - am1 * cos + shelf, 2 * (am1 - ap1 * cos), ap1 - am1 * cos - shelf);
            }
            default:
            {
                var a = Math.Pow(10, gainDb / 40.0);
                return new BiquadMagSq(1 + alpha * a, -2 * cos, 1 - alpha * a, 1 + alpha / a, -2 * cos, 1 - alpha / a);
            }
        }
    }

    public static double SteadyOutputDb(EffectConfig effect, double inputDb)
    {
        if (!effect.Enabled) { return inputDb; }
        var wet = Wet(effect);
        var processed = ProcessedOutputDb(effect, inputDb);
        // Every gain here is real and positive, so the blend is a level sum.
        // -100 dB is the previews' floor for silence (a fully closed gate).
        if (wet >= 1) { return processed; }
        return inputDb + BlendDb(wet, processed <= -100 ? -400 : processed - inputDb);
    }

    private static double ProcessedOutputDb(EffectConfig effect, double inputDb)
    {
        return effect.Kind switch
        {
            EffectKind.Gain => inputDb + effect.GainDb,
            EffectKind.Compressor => CompressorOutputDb(effect, inputDb),
            EffectKind.Limiter => Math.Min(inputDb + effect.GainDb, effect.CeilingDb),
            // Opening curve only; the real gate closes 6 dB lower and smooths
            // gain with attack/hold/release. The chart labels that distinction.
            EffectKind.Gate => inputDb >= effect.ThresholdDb
                ? inputDb
                : effect.RangeDb <= -100 ? -100 : Math.Max(-100, inputDb + effect.RangeDb),
            _ => inputDb
        };
    }

    private static double CompressorOutputDb(EffectConfig effect, double inputDb)
    {
        var over = inputDb - effect.ThresholdDb;
        var slope = 1.0 / effect.Ratio - 1.0;
        var reduction = effect.KneeDb > 0 && Math.Abs(over) <= effect.KneeDb / 2.0
            ? slope * Math.Pow(over + effect.KneeDb / 2.0, 2) / (2.0 * effect.KneeDb)
            : over > 0 ? slope * over : 0.0;
        if (effect.Mix >= 100) { return inputDb + reduction + effect.GainDb; }
        var mix = Math.Clamp(effect.Mix / 100.0, 0.0, 1.0);
        var wet = Math.Pow(10.0, (reduction + effect.GainDb) / 20.0);
        var gain = 1.0 - mix + mix * wet;
        return inputDb + 20.0 * Math.Log10(Math.Max(gain, 1e-6));
    }

    public static double ToSlider(double value, double min, double max, bool logarithmic) =>
        logarithmic
            ? Math.Clamp(Math.Log(Math.Clamp(value, min, max) / min) / Math.Log(max / min), 0, 1)
            : Math.Clamp((value - min) / (max - min), 0, 1);

    public static double FromSlider(double value, double min, double max, bool logarithmic) =>
        logarithmic ? min * Math.Pow(max / min, Math.Clamp(value, 0, 1)) : min + (max - min) * Math.Clamp(value, 0, 1);

    /// <summary>Nearest equal-temperament pitch (A4 = 440 Hz) for a frequency readout.</summary>
    public static string NoteName(double hz)
    {
        if (hz <= 0 || !double.IsFinite(hz)) { return ""; }
        var midi = (int)Math.Round(69.0 + 12.0 * Math.Log2(hz / 440.0));
        var pitch = ((midi % 12) + 12) % 12;
        var octave = (midi / 12) - 1;
        return $"{PitchNames[pitch]}{octave}";
    }

    public static string FormatFrequency(double hz) =>
        hz >= 1000 ? $"{hz / 1000:0.##} kHz" : $"{hz:0.#} Hz";

    /// <summary>
    /// Parses typed parameter input such as "1.5k", "250 Hz", "-6 dB", "4:1", "80%", or "-inf".
    /// </summary>
    public static bool TryParseParameter(string? text, double min, double max, out double value)
    {
        value = 0;
        if (string.IsNullOrWhiteSpace(text)) { return false; }
        var raw = text.Trim();
        if (raw.StartsWith("-inf", StringComparison.OrdinalIgnoreCase) || raw.Contains('∞'))
        {
            value = min;
            return true;
        }
        var multiplier = 1.0;
        if (raw.EndsWith("khz", StringComparison.OrdinalIgnoreCase)) { multiplier = 1000; raw = raw[..^3]; }
        else if (raw.EndsWith("hz", StringComparison.OrdinalIgnoreCase)) { raw = raw[..^2]; }
        else if (raw.EndsWith("db", StringComparison.OrdinalIgnoreCase)) { raw = raw[..^2]; }
        else if (raw.EndsWith("ms", StringComparison.OrdinalIgnoreCase)) { raw = raw[..^2]; }
        else if (raw.EndsWith(":1", StringComparison.Ordinal)) { raw = raw[..^2]; }
        else if (raw.EndsWith("%", StringComparison.Ordinal)) { raw = raw[..^1]; }
        else if (raw.EndsWith("k", StringComparison.OrdinalIgnoreCase)) { multiplier = 1000; raw = raw[..^1]; }
        raw = raw.Trim();
        if (raw.StartsWith("Q", StringComparison.OrdinalIgnoreCase)) { raw = raw[1..].Trim(); }
        if (!double.TryParse(raw, NumberStyles.Float, CultureInfo.CurrentCulture, out var parsed)
            && !double.TryParse(raw, NumberStyles.Float, CultureInfo.InvariantCulture, out parsed))
        {
            return false;
        }
        if (!double.IsFinite(parsed)) { return false; }
        value = Math.Clamp(parsed * multiplier, min, max);
        return true;
    }
}

/// <summary>Where a parameter value sits on a knob or fader, as 0 to 1.</summary>
public static class ParameterScale
{
    /// <summary>
    /// Bipolar ranges that are not symmetric keep 0 at the middle: each side is
    /// spread over its own half, so a gain of 0 dB points straight up.
    /// </summary>
    private static bool Centered(double min, double max, bool logarithmic, bool bipolar) =>
        bipolar && !logarithmic && min < 0 && max > 0;

    public static double ToNorm(double value, double min, double max, bool logarithmic, bool bipolar)
    {
        if (!Centered(min, max, logarithmic, bipolar)) { return EffectResponse.ToSlider(value, min, max, logarithmic); }
        var clamped = Math.Clamp(value, min, max);
        return clamped < 0 ? 0.5 * (clamped - min) / -min : 0.5 + 0.5 * clamped / max;
    }

    public static double FromNorm(double norm, double min, double max, bool logarithmic, bool bipolar)
    {
        if (!Centered(min, max, logarithmic, bipolar)) { return EffectResponse.FromSlider(norm, min, max, logarithmic); }
        var clamped = Math.Clamp(norm, 0, 1);
        return clamped < 0.5 ? min + (clamped / 0.5) * -min : (clamped - 0.5) / 0.5 * max;
    }
}
