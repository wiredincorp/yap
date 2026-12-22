using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// How much of an effect is heard (<see cref="EffectConfig.Mix"/>, 0 to 100%):
/// the engine blends the untouched input back in below 100%. The wheel over a
/// sidebar row and plus/minus change it in steps.
/// </summary>
public static class EffectAmount
{
    public const float CoarseStep = 5, FineStep = 1;

    // Keep sub-step travel between events, including when Shift changes mid-drag.
    public static double Drag(double amount, double pixelsUp, bool fine) =>
        Math.Clamp(amount + pixelsUp / (fine ? 6 : 1.5), 0, 100);

    /// <summary>One step up or down, landing on the step grid: 37% goes up to 40%, not 42%.</summary>
    public static float Next(float mix, int direction, bool fine)
    {
        var step = fine ? FineStep : CoarseStep;
        var onGrid = direction > 0 ? MathF.Floor(mix / step + 1e-3f) : MathF.Ceiling(mix / step - 1e-3f);
        return Math.Clamp((onGrid + Math.Sign(direction)) * step, 0f, 100f);
    }

    /// <summary>What a row shows while its amount changes.</summary>
    public static string Label(EffectConfig value) => value.Mix <= 0.5f ? "Amount 0% · untouched" : $"Amount {value.Mix:0}%";

    /// <summary>The compressor names its own mix; every other effect below full amount says how much is heard.</summary>
    public static string WithAmount(string summary, EffectConfig value) =>
        value.Kind == EffectKind.Compressor || value.Mix >= 99.5f ? summary : $"{summary} · {value.Mix:0}%";
}
