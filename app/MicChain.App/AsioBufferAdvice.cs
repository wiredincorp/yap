using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>One entry in the ASIO buffer picker.</summary>
public sealed record AsioBufferOption(AsioBuffer Value, string Label);

/// <summary>
/// The ASIO buffer picker and its advice: the driver's smallest, preferred and largest sizes as
/// Lowest, Balanced and Safe, and one step up when the input drops out.
/// </summary>
public static class AsioBufferAdvice
{
    /// <summary>What the choice trades, for the setting's description.</summary>
    public const string Trade =
        "Smaller is less delay, but can click on a busy PC. yap stops audio for a moment to change it, " +
        "and some interfaces then use the new size in every app.";

    public static string Name(AsioBuffer choice) => choice switch
    {
        AsioBuffer.Lowest => "Lowest",
        AsioBuffer.Safe => "Safe",
        _ => "Balanced",
    };

    /// <summary>The size <paramref name="choice"/> stands for with this driver, in samples.</summary>
    public static int Frames(AsioBufferState sizes, AsioBuffer choice) => choice switch
    {
        AsioBuffer.Lowest => sizes.Min,
        AsioBuffer.Safe => sizes.Max,
        _ => sizes.Preferred,
    };

    /// <summary>"128 samples (2.7 ms)", or just the samples while the rate is unknown.</summary>
    public static string Size(int frames, int sampleRate) => sampleRate > 0
        ? $"{frames} samples ({frames * 1000.0 / sampleRate:0.#} ms)"
        : $"{frames} samples";

    /// <summary>
    /// The picker's three entries. With the driver's sizes known each names its size and delay;
    /// before the driver has been opened they say what they stand for.
    /// </summary>
    public static IReadOnlyList<AsioBufferOption> Options(AsioBufferState? sizes, int sampleRate)
    {
        if (sizes is null)
        {
            return (AsioBufferOption[])
            [
                new(AsioBuffer.Lowest, "Lowest: the driver's smallest"),
                new(AsioBuffer.Balanced, "Balanced: as set in its control panel"),
                new(AsioBuffer.Safe, "Safe: the driver's largest"),
            ];
        }
        return (AsioBufferOption[])
        [
            new(AsioBuffer.Lowest, $"Lowest · {Size(sizes.Min, sampleRate)}"),
            new(AsioBuffer.Balanced, $"Balanced · {Size(sizes.Preferred, sampleRate)}"),
            new(AsioBuffer.Safe, $"Safe · {Size(sizes.Max, sampleRate)}"),
        ];
    }

    /// <summary>
    /// What to say when the input drops out at its buffer: one step up, to the next choice that
    /// is a longer buffer. <c>null</c> at the longest, where a larger buffer cannot help.
    /// </summary>
    public static string? Suggestion(AsioBufferState sizes, int sampleRate) => sizes.StepUp is { } up
        ? $"The ASIO input is dropping out at {Name(sizes.Choice)} ({Size(sizes.Frames, sampleRate)}). " +
          $"One step up, {Name(up)} ({Size(Frames(sizes, up), sampleRate)}), adds " +
          $"{Delay(Frames(sizes, up) - sizes.Frames, sampleRate)} and should hold."
        : null;

    /// <summary>
    /// Identifies one ASIO stream for <see cref="AsioDropoutWatch"/>: the driver and the buffer it
    /// runs at. <c>null</c> while the input is not on ASIO.
    /// </summary>
    public static string? StreamKey(StreamInfo? capture) =>
        capture is { AsioDriver: { } driver, AsioBuffer: { } buffer } ? $"{driver}|{buffer.Choice}|{buffer.Frames}" : null;

    private static string Delay(int frames, int sampleRate) => sampleRate > 0
        ? $"{frames * 1000.0 / sampleRate:0.#} ms"
        : $"{frames} samples";
}

/// <summary>
/// Watches the input's dropout counters while it runs on ASIO, and says when they come often
/// enough to suggest a longer buffer: <see cref="Threshold"/> dropouts within
/// <see cref="Window"/>, not counting the first <see cref="Settle"/> of a stream, when devices
/// start up unevenly. Counters come from the engine's meters and start again with each stream.
/// </summary>
public sealed class AsioDropoutWatch
{
    public static readonly TimeSpan Settle = TimeSpan.FromSeconds(5);
    public static readonly TimeSpan Window = TimeSpan.FromSeconds(30);
    public const int Threshold = 3;

    private readonly Queue<TimeSpan> _dropouts = new();
    private string? _key;
    private TimeSpan _since;
    private ulong _last;
    private bool _glitching;

    /// <summary>Whether the stream <paramref name="key"/> names has been dropping out.</summary>
    public bool GlitchingFor(string? key) => key is not null && key == _key && _glitching;

    /// <summary>
    /// Takes one meter reading at <paramref name="now"/>: <paramref name="dropouts"/> is the
    /// stream's count so far. A different <paramref name="key"/> (another driver or buffer)
    /// starts over; <c>null</c> stops watching. Returns whether the stream is dropping out.
    /// </summary>
    public bool Observe(string? key, TimeSpan now, ulong dropouts)
    {
        if (key is null || key != _key)
        {
            _key = key;
            _since = now;
            _last = dropouts;
            _dropouts.Clear();
            _glitching = false;
            return false;
        }
        if (dropouts < _last)
        {
            // The stream was opened again with the same buffer: its counters start over.
            _since = now;
            _last = dropouts;
            return _glitching;
        }
        var added = dropouts - _last;
        _last = dropouts;
        if (now - _since < Settle) { return _glitching; }
        for (ulong i = 0; i < Math.Min(added, (ulong)Threshold); i++) { _dropouts.Enqueue(now); }
        while (_dropouts.Count > 0 && now - _dropouts.Peek() > Window) { _dropouts.Dequeue(); }
        if (_dropouts.Count >= Threshold) { _glitching = true; }
        return _glitching;
    }
}
