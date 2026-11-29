using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Analytical previews of the built-in Rust DSP, never a fake spectrum.</summary>
public static class EffectResponse
{
    public static double FrequencyDb(EffectConfig effect, double hz, double sampleRate)
    {
        if (!effect.Enabled) { return 0; }
        return effect.Kind switch
        {
            EffectKind.Gain => effect.GainDb,
            EffectKind.HighPass => BandDb(EqShape.LowCut,effect.FrequencyHz,0,effect.Q,hz,sampleRate),
            // Cascaded biquads: their dB responses add.
            EffectKind.Equalizer => effect.EffectiveBands().Where(band=>band.Enabled)
                .Sum(band=>BandDb(band,hz,sampleRate)),
            _ => 0
        };
    }

    public static double BandDb(EqBand band,double hz,double sampleRate) =>
        BandDb(band.Shape,band.FrequencyHz,band.GainDb,band.Q,hz,sampleRate);

    public static double BandDb(EqShape shape,double frequencyHz,double gainDb,double q,double hz,double sampleRate)
    {
        // Same RBJ equations and Nyquist guard as Biquad::design in chain.rs. The UI does no DSP.
        var omega = 2 * Math.PI * Math.Min(frequencyHz, sampleRate * 0.45) / sampleRate;
        var cos = Math.Cos(omega);
        var alpha = Math.Sin(omega) / (2 * q);
        var a=Math.Pow(10,gainDb/40.0);
        var shelf=2*Math.Sqrt(a)*alpha;
        var (b0,b1,b2,a0,a1,a2) = shape switch
        {
            EqShape.LowShelf => (a*((a+1)-(a-1)*cos+shelf), 2*a*((a-1)-(a+1)*cos), a*((a+1)-(a-1)*cos-shelf),
                (a+1)+(a-1)*cos+shelf, -2*((a-1)+(a+1)*cos), (a+1)+(a-1)*cos-shelf),
            EqShape.HighShelf => (a*((a+1)+(a-1)*cos+shelf), -2*a*((a-1)+(a+1)*cos), a*((a+1)+(a-1)*cos-shelf),
                (a+1)-(a-1)*cos+shelf, 2*((a-1)-(a+1)*cos), (a+1)-(a-1)*cos-shelf),
            EqShape.LowCut => ((1+cos)/2, -(1+cos), (1+cos)/2, 1+alpha, -2*cos, 1-alpha),
            EqShape.HighCut => ((1-cos)/2, 1-cos, (1-cos)/2, 1+alpha, -2*cos, 1-alpha),
            EqShape.Notch => (1, -2*cos, 1, 1+alpha, -2*cos, 1-alpha),
            _ => (1+alpha*a, -2*cos, 1-alpha*a, 1+alpha/a, -2*cos, 1-alpha/a)
        };
        var phase=2*Math.PI*Math.Clamp(hz,0,sampleRate/2)/sampleRate;
        static double Power(double c0,double c1,double c2,double phase) =>
            Math.Pow(c0+c1*Math.Cos(phase)+c2*Math.Cos(2*phase),2)+
            Math.Pow(c1*Math.Sin(phase)+c2*Math.Sin(2*phase),2);
        var numerator=Power(b0,b1,b2,phase);
        var denominator=Power(a0,a1,a2,phase);
        return 10*Math.Log10(Math.Max(numerator,1e-24)/Math.Max(denominator,1e-24));
    }

    public static double SteadyOutputDb(EffectConfig effect,double inputDb)
    {
        if (!effect.Enabled) { return inputDb; }
        return effect.Kind switch
        {
            EffectKind.Gain => inputDb+effect.GainDb,
            EffectKind.Compressor => effect.GainDb+(inputDb>effect.ThresholdDb
                ? effect.ThresholdDb+(inputDb-effect.ThresholdDb)/effect.Ratio : inputDb),
            EffectKind.Limiter => Math.Min(inputDb,effect.CeilingDb),
            // Opening curve only; the real gate closes 6 dB lower and smooths
            // gain with attack/release. The chart labels that distinction.
            EffectKind.Gate => inputDb>=effect.ThresholdDb ? inputDb : -100,
            _ => inputDb
        };
    }

    public static double ToSlider(double value,double min,double max,bool logarithmic) =>
        logarithmic ? Math.Log(value/min)/Math.Log(max/min) : (value-min)/(max-min);
    public static double FromSlider(double value,double min,double max,bool logarithmic) =>
        logarithmic ? min*Math.Pow(max/min,Math.Clamp(value,0,1)) : min+(max-min)*Math.Clamp(value,0,1);
}
