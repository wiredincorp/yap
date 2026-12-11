using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// Where Add effect puts a new effect. Most go at the end of the chain. Noise
/// suppression goes where it works best: after the high-pass, which takes out
/// the rumble first, and before the gate, compressor and limiter, which react
/// to level. A compressor in front of it would raise the noise between words
/// before the noise could be removed.
/// </summary>
public static class EffectPlacement
{
    /// <summary>
    /// The index to insert an effect of <paramref name="kind"/> at, in a chain
    /// of <paramref name="chain"/>. Existing effects never move.
    /// </summary>
    /// <remarks>
    /// Noise suppression: right after the last high-pass that comes before the
    /// first gate, compressor or limiter. With no such high-pass, right before
    /// that first gate, compressor or limiter. With none of those either, at the
    /// end. Plugins count as neither, as their kind of processing is unknown.
    /// </remarks>
    public static int InsertIndex(IReadOnlyList<EffectKind> chain, EffectKind kind)
    {
        if (kind != EffectKind.NoiseSuppression) { return chain.Count; }
        var limit = chain.Count;
        for (var i = 0; i < chain.Count; i++)
        {
            if (chain[i] is EffectKind.Gate or EffectKind.Compressor or EffectKind.Limiter) { limit = i; break; }
        }
        for (var i = limit - 1; i >= 0; i--)
        {
            if (chain[i] == EffectKind.HighPass) { return i + 1; }
        }
        return limit;
    }
}
