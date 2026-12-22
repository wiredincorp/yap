using System.Globalization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// What the preset popover says about presets, apart from WinUI: how the current chain differs
/// from the loaded preset in plain words, the name a typed title is saved under, and how long ago
/// a preset was saved. Plugin state is not compared: the engine does not report it, so a plugin
/// counts as unchanged while the same plugin sits in the same place.
/// </summary>
public static class PresetDiff
{
    private const float Epsilon = 0.0005f;

    /// <summary>Whether <paramref name="current"/> sounds different from <paramref name="preset"/>.</summary>
    public static bool Differs(ChainConfig preset, ChainConfig current) => Changes(preset, current, limit: 1).Count > 0;

    /// <summary>
    /// The changes from <paramref name="preset"/> to <paramref name="current"/>, one line each, such
    /// as "Compressor ratio 3:1 → 4:1" or "Added Limiter"; at most <paramref name="limit"/> lines.
    /// </summary>
    public static IReadOnlyList<string> Changes(ChainConfig preset, ChainConfig current, int limit = int.MaxValue)
    {
        var lines = new List<string>();
        void Add(string line) { if (lines.Count < limit) { lines.Add(line); } }
        if (preset.Bypassed != current.Bypassed) { Add(current.Bypassed ? "Effects bypassed" : "Effects back on"); }

        // Pair each effect with the same kind (or the same plugin) in order: the second
        // compressor of one chain with the second of the other.
        var used = new bool[current.Effects.Count];
        var pairs = new List<(EffectConfig From, EffectConfig To, int ToIndex)>();
        var removed = new List<EffectConfig>();
        foreach (var effect in preset.Effects)
        {
            var match = -1;
            for (var i = 0; i < current.Effects.Count; i++)
            {
                if (!used[i] && Key(current.Effects[i]) == Key(effect)) { match = i; break; }
            }
            if (match < 0) { removed.Add(effect); continue; }
            used[match] = true;
            pairs.Add((effect, current.Effects[match], match));
        }
        foreach (var effect in removed) { Add($"Removed {Name(effect)}"); }
        for (var i = 0; i < current.Effects.Count; i++)
        {
            if (!used[i]) { Add($"Added {Name(current.Effects[i])}"); }
        }
        for (var i = 1; i < pairs.Count; i++)
        {
            if (pairs[i].ToIndex < pairs[i - 1].ToIndex) { Add("Effects reordered"); break; }
        }
        var counts = preset.Effects.GroupBy(Key).ToDictionary(g => g.Key, g => g.Count());
        foreach (var (from, to, _) in pairs)
        {
            if (lines.Count >= limit) { break; }
            var name = Name(to);
            // Two of a kind: number them so the lines stay apart.
            if (counts.GetValueOrDefault(Key(to)) > 1) { name = $"{name} {pairs.Where(p => Key(p.To) == Key(to)).ToList().FindIndex(p => ReferenceEquals(p.To, to)) + 1}"; }
            if (from.Enabled != to.Enabled) { Add(to.Enabled ? $"{name} on" : $"{name} off"); }
            foreach (var line in Parameters(name, from, to)) { Add(line); }
        }
        return lines;
    }

    private static string Key(EffectConfig effect) =>
        effect.Kind == EffectKind.Plugin ? $"plugin:{effect.Plugin?.ClassId}:{effect.Plugin?.Path}" : effect.Kind.ToString();

    /// <summary>An effect's short name, or a plugin's own.</summary>
    public static string Name(EffectConfig effect) => effect.Kind switch
    {
        EffectKind.Plugin => effect.Plugin?.Name is { Length: > 0 } plugin ? plugin : "Plugin",
        EffectKind.HighPass => "High-pass",
        EffectKind.Equalizer => "EQ",
        EffectKind.NoiseSuppression => "Noise suppression",
        _ => effect.Kind.ToString(),
    };

    private static IEnumerable<string> Parameters(string name, EffectConfig a, EffectConfig b)
    {
        static bool Moved(float x, float y) => Math.Abs(x - y) > Epsilon;
        string? Db(string what, float x, float y, bool signed = true) =>
            Moved(x, y) ? $"{Label(name, what)} {Decibels(x, signed)} → {Decibels(y, signed)}" : null;
        string? Ms(string what, float x, float y) => Moved(x, y) ? $"{Label(name, what)} {Number(x)} ms → {Number(y)} ms" : null;
        string? Flag(string what, bool x, bool y) => x == y ? null : $"{Label(name, what)} {(y ? "on" : "off")}";
        var lines = a.Kind switch
        {
            EffectKind.Gain => new string?[] { Db("", a.GainDb, b.GainDb) },
            EffectKind.HighPass => new string?[]
            {
                Moved(a.FrequencyHz, b.FrequencyHz) ? $"{name} {Hertz(a.FrequencyHz)} → {Hertz(b.FrequencyHz)}" : null,
                Moved(a.SlopeDb, b.SlopeDb) ? $"{name} slope {Number(a.SlopeDb)} → {Number(b.SlopeDb)} dB/oct" : null,
            },
            EffectKind.Gate => new string?[]
            {
                Db("threshold", a.ThresholdDb, b.ThresholdDb, signed: false), Db("range", a.RangeDb, b.RangeDb, signed: false),
                Ms("attack", a.AttackMs, b.AttackMs), Ms("hold", a.HoldMs, b.HoldMs), Ms("release", a.ReleaseMs, b.ReleaseMs),
                Flag("voice only", a.VoiceAware, b.VoiceAware),
            },
            EffectKind.Compressor => new string?[]
            {
                Db("threshold", a.ThresholdDb, b.ThresholdDb, signed: false),
                Moved(a.Ratio, b.Ratio) ? $"{name} ratio {Number(a.Ratio)}:1 → {Number(b.Ratio)}:1" : null,
                Ms("attack", a.AttackMs, b.AttackMs), Ms("release", a.ReleaseMs, b.ReleaseMs),
                Db("knee", a.KneeDb, b.KneeDb, signed: false), Db("makeup", a.GainDb, b.GainDb),
                Moved(a.Mix, b.Mix) ? $"{name} mix {Number(a.Mix)}% → {Number(b.Mix)}%" : null,
            },
            EffectKind.Limiter => new string?[]
            {
                Db("drive", a.GainDb, b.GainDb), Db("ceiling", a.CeilingDb, b.CeilingDb), Ms("release", a.ReleaseMs, b.ReleaseMs),
            },
            EffectKind.NoiseSuppression => new string?[]
            {
                Db("amount", a.RangeDb, b.RangeDb, signed: false),
                a.HighQuality == b.HighQuality && a.Inline == b.Inline ? null : $"{name} mode {Mode(a)} → {Mode(b)}",
            },
            EffectKind.Equalizer => Bands(name, a.EffectiveBands(), b.EffectiveBands()),
            _ => Array.Empty<string?>(),
        };
        return lines.OfType<string>();
    }

    private static IEnumerable<string?> Bands(string name, IReadOnlyList<EqBand> a, IReadOnlyList<EqBand> b)
    {
        if (a.Count != b.Count) { yield return $"{name} bands {a.Count} → {b.Count}"; yield break; }
        for (var i = 0; i < a.Count; i++)
        {
            if (SameBand(a[i], b[i])) { continue; }
            var from = Band(a[i]);
            var to = Band(b[i]);
            yield return from == to
                ? $"{name} band {i + 1} {(a[i].Enabled != b[i].Enabled ? (b[i].Enabled ? "on" : "off") : "changed")}"
                : $"{name} band {i + 1} {from} → {to}";
        }
    }

    private static bool SameBand(EqBand x, EqBand y) =>
        x.Shape == y.Shape && x.Enabled == y.Enabled
        && Math.Abs(x.FrequencyHz - y.FrequencyHz) <= Epsilon
        && Math.Abs(x.GainDb - y.GainDb) <= Epsilon
        && Math.Abs(x.Q - y.Q) <= Epsilon
        && Math.Abs(x.SlopeDb - y.SlopeDb) <= Epsilon
        && Math.Abs(x.RangeDb - y.RangeDb) <= Epsilon
        && Math.Abs(x.ThresholdDb - y.ThresholdDb) <= Epsilon;

    private static string Band(EqBand band) => band.HasGain
        ? $"{Hertz(band.FrequencyHz)} {Decibels(band.GainDb, true)}"
        : $"{band.Shape switch { EqShape.LowCut => "low cut", EqShape.HighCut => "high cut", EqShape.BandPass => "band-pass", _ => band.Shape.ToString().ToLowerInvariant() }} {Hertz(band.FrequencyHz)}";

    private static string Mode(EffectConfig effect) => effect.HighQuality ? "high quality" : effect.Inline ? "inline" : "standard";

    private static string Label(string name, string what) => what.Length == 0 ? name : $"{name} {what}";

    private static string Number(float value) =>
        Math.Abs(value - MathF.Round(value)) < Epsilon ? MathF.Round(value).ToString("0", CultureInfo.InvariantCulture) : value.ToString("0.#", CultureInfo.InvariantCulture);

    private static string Decibels(float value, bool signed) =>
        (signed && value > Epsilon ? "+" : string.Empty) + value.ToString("0.0", CultureInfo.InvariantCulture).Replace("-", "−") + " dB";

    private static string Hertz(float hz) => hz >= 1000
        ? (hz / 1000).ToString("0.##", CultureInfo.InvariantCulture) + " kHz"
        : hz.ToString("0", CultureInfo.InvariantCulture) + " Hz";

    // ---- Names ------------------------------------------------------------------------

    /// <summary>The longest name the engine keeps.</summary>
    public const int MaxName = 64;

    /// <summary>
    /// The name a typed title is saved under: the engine keeps lowercase letters, digits, hyphens
    /// and underscores, so "Clean voice copy" becomes "clean-voice-copy". Null when nothing usable
    /// is left.
    /// </summary>
    public static string? SaveName(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) { return null; }
        var builder = new System.Text.StringBuilder();
        foreach (var c in text.Trim().ToLowerInvariant().Normalize(System.Text.NormalizationForm.FormD))
        {
            if (c is >= 'a' and <= 'z' or >= '0' and <= '9' or '_') { builder.Append(c); }
            else if (c is '-' or ' ' or '.' or '/' or '\\' or ':' or '+' or ',')
            {
                if (builder.Length > 0 && builder[^1] != '-') { builder.Append('-'); }
            }
            // Accents (decomposed above) and anything else are dropped.
        }
        var name = builder.ToString().Trim('-');
        if (name.Length > MaxName) { name = name[..MaxName].TrimEnd('-'); }
        return name.Length == 0 ? null : name;
    }

    /// <summary>A name for a copy that no saved preset has yet: "voice-copy", then "voice-copy-2".</summary>
    public static string CopyName(string name, IReadOnlyCollection<string> taken)
    {
        var stem = SaveName(name) ?? "preset";
        for (var i = 1; ; i++)
        {
            var suffix = i == 1 ? "-copy" : $"-copy-{i}";
            var candidate = stem[..Math.Min(stem.Length, MaxName - suffix.Length)].TrimEnd('-') + suffix;
            if (!taken.Contains(candidate)) { return candidate; }
        }
    }

    /// <summary>How long ago a preset was saved, in a few words: "just now", "5 min ago", "2 days ago".</summary>
    public static string Age(long savedMs, DateTimeOffset now)
    {
        if (savedMs <= 0) { return string.Empty; }
        var span = now - DateTimeOffset.FromUnixTimeMilliseconds(savedMs);
        if (span < TimeSpan.FromMinutes(1)) { return "just now"; }
        if (span < TimeSpan.FromHours(1)) { return $"{(int)span.TotalMinutes} min ago"; }
        if (span < TimeSpan.FromDays(1)) { var h = (int)span.TotalHours; return h == 1 ? "1 hour ago" : $"{h} hours ago"; }
        if (span < TimeSpan.FromDays(2)) { return "yesterday"; }
        if (span < TimeSpan.FromDays(30)) { return $"{(int)span.TotalDays} days ago"; }
        var date = DateTimeOffset.FromUnixTimeMilliseconds(savedMs).ToLocalTime();
        return date.Year == now.ToLocalTime().Year ? date.ToString("d MMM", CultureInfo.CurrentCulture) : date.ToString("d MMM yyyy", CultureInfo.CurrentCulture);
    }
}
