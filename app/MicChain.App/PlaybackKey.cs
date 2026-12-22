using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Live detection state for the headphone playback key detector.</summary>
internal enum PlaybackKeyState
{
    Silent,
    Gathering,
    Insufficient,
    Detected,
}

/// <summary>Estimate a musical key from the headphone input spectrum, before any EQ.
/// Each frame contributes a normalized pitch-class histogram, so a loud drum hit
/// can't dominate several seconds of quieter music.</summary>
internal sealed class PlaybackKey
{
    private static readonly string[] Names = ["C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B"];
    // Krumhansl-Kessler profiles, indexed by semitones from the tonic.
    private static readonly double[] Major = Normalize([6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88]);
    private static readonly double[] Minor = Normalize([6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17]);
    private readonly double[] _chroma = new double[12];
    private long _lastFrame, _lastTone;
    private bool _hasFrame, _hasTone;
    private double _seconds;
    private int _frames;

    public string? Estimate { get; private set; }
    public bool Silent { get; private set; } = true;
    public PlaybackKeyState State { get; private set; } = PlaybackKeyState.Silent;
    public ReadOnlySpan<double> Chroma => _chroma;
    public static string Note(int pitch) => Names[pitch];

    public void Clear()
    {
        _lastTone = _lastFrame = _frames = 0;
        _hasFrame = _hasTone = false;
        _seconds = 0;
        Array.Clear(_chroma);
        Estimate = null;
        Silent = true;
        State = PlaybackKeyState.Silent;
    }

    public void Observe(ReadOnlySpan<float> spectrum, long nowMs)
    {
        if (spectrum.Length != AnalysisSnapshot.Bins) { Clear(); return; }
        var elapsed = _hasFrame ? nowMs - _lastFrame : 0;
        if (_hasFrame && (elapsed > 750 || elapsed < 0)) { Clear(); elapsed = 0; }
        _hasFrame = true;
        _lastFrame = nowMs;

        var loudest = AnalysisSnapshot.FloorDb;
        foreach (var db in spectrum) { if (float.IsFinite(db)) { loudest = Math.Max(db, loudest); } }
        if (loudest < -65) { Clear(); return; }

        Span<double> notes = stackalloc double[12];
        notes.Clear();
        double total = 0;
        for (var i = 3; i < spectrum.Length - 3; i++)
        {
            var hz = AnalysisSnapshot.BinFrequency(i);
            // The 4096-point FFT cannot separate semitones in the low bass.
            if (hz < 150 || hz > 2500) { continue; }
            var db = spectrum[i];
            var left = spectrum[i - 1];
            var right = spectrum[i + 1];
            if (!(db > left && db >= right && db >= loudest - 32)) { continue; }
            var prominence = db - Math.Max(spectrum[i - 3], spectrum[i + 3]);
            if (!(prominence >= 4)) { continue; }

            // Interpolate on the analyzer's logarithmic frequency axis.
            var offset = 0.5 * (left - right) / (left - 2 * db + right);
            var semitone = 69 + 12 * Math.Log2(hz / 440) + offset * 12 * Math.Log2(1000) / (AnalysisSnapshot.Bins - 1);
            if (!double.IsFinite(semitone)) { continue; }
            var note = (int)Math.Round(semitone);
            var weight = Math.Pow(10, (db - loudest) / 40) * Math.Min(1, prominence / 12)
                * (1 - Math.Abs(semitone - note)) * Math.Min(1, 800 / hz);
            notes[note % 12] += weight;
            total += weight;
        }

        if (total < 0.1)
        {
            if (!_hasTone || nowMs - _lastTone > 500)
            {
                ResetTonal();
                State = PlaybackKeyState.Insufficient;
            }
            Silent = false;
            return;
        }

        Silent = false;
        _hasTone = true;
        _lastTone = nowMs;
        var dt = _frames == 0 ? 0 : Math.Min(elapsed, 125) / 1000.0;
        var decay = Math.Exp(-dt / 3);
        for (var i = 0; i < 12; i++) { _chroma[i] = _chroma[i] * decay + notes[i] / total; }
        _seconds += dt;
        _frames++;
        if (_seconds >= 1.8 && _frames >= 18)
        {
            Estimate = Match();
            State = Estimate is not null ? PlaybackKeyState.Detected : PlaybackKeyState.Insufficient;
        }
        else
        {
            State = PlaybackKeyState.Gathering;
        }
    }

    private void ResetTonal()
    {
        _lastTone = _frames = 0;
        _hasTone = false;
        _seconds = 0;
        Array.Clear(_chroma);
        Estimate = null;
    }

    private string? Match()
    {
        double sum = 0, squares = 0;
        foreach (var value in _chroma) { sum += value; squares += value * value; }
        var strong = 0;
        foreach (var value in _chroma) { if (value > sum * 0.075) { strong++; } }
        var norm = Math.Sqrt(Math.Max(0, squares - sum * sum / 12));
        if (strong < 3 || norm < sum * 0.1) { return null; }

        double best = -1, second = -1;
        string? result = null;
        for (var key = 0; key < 24; key++)
        {
            var profile = key < 12 ? Major : Minor;
            double score = 0;
            for (var j = 0; j < 12; j++) { score += _chroma[(key + j) % 12] * profile[j]; }
            score /= norm;
            if (score <= best) { second = Math.Max(second, score); continue; }
            second = best;
            best = score;
            result = Labels[key];
        }
        return best >= 0.66 && best - second >= 0.07 ? result : null;
    }

    private static readonly string[] Labels = [.. Names.Select(n => n + " major"), .. Names.Select(n => n + " minor")];

    private static double[] Normalize(double[] profile)
    {
        var mean = profile.Average();
        var norm = Math.Sqrt(profile.Sum(x => (x - mean) * (x - mean)));
        return profile.Select(x => (x - mean) / norm).ToArray();
    }
}
