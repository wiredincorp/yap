using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// What the sound check panel says and offers at each point: record 10 seconds of the processed
/// mic, then hear them back on the monitor. No UI types, so the tests can reach it.
/// </summary>
public static class SoundCheckFlow
{
    public const string Capability = "soundCheck.v1";
    /// <summary>How long the check records, as the roadmap asks.</summary>
    public const double Seconds = 10;
    /// <summary>Peaks below this (dBFS) suggest the mic's gain is low for speech.</summary>
    public const float QuietDb = -24;
    /// <summary>Peaks above this (dBFS) are at or near clipping.</summary>
    public const float LoudDb = -0.5f;

    public static bool Supported(IReadOnlyCollection<string>? capabilities) => capabilities?.Contains(Capability) == true;

    /// <summary>Recording, waiting for the playback device, or playing.</summary>
    public static bool IsActive(SoundCheckState? state) => state?.Phase is "recording" or "waiting" or "playing";

    /// <summary>How far the current part is, 0 to 1; recording and playback each fill the bar once.</summary>
    public static double Progress(SoundCheckState? state) =>
        state is { Seconds: > 0 } s ? Math.Clamp(s.Position / s.Seconds, 0, 1) : 0;

    /// <summary>The button's label: start, stop, or start again after a check.</summary>
    public static string ButtonLabel(SoundCheckState? state) => state?.Phase switch
    {
        "recording" or "waiting" or "playing" => "Stop",
        "done" or "stopped" => "Check again",
        _ => "Sound check",
    };

    /// <summary>One line on where the check is, or what it is for before it runs.</summary>
    public static string Describe(SoundCheckState? state, bool audioRunning)
    {
        switch (state?.Phase)
        {
            case "recording":
                var left = Math.Max(1, (int)Math.Ceiling(state.Seconds - state.Position));
                return $"Recording: talk as you normally would. {left} s left.";
            case "waiting":
                return "Getting the playback ready…";
            case "playing":
                return state.Output is { Length: > 0 } output ? $"Playing back on {output}. This is what others hear." : "Playing back. This is what others hear.";
            case "done":
                return LevelNote(state.PeakDb) is { } note ? $"Done. {note}" : "Done. Run it again after changing your effects to compare.";
            case "stopped":
                return state.Error ?? "Stopped.";
        }
        return audioRunning
            ? $"Records {Seconds:0} seconds of your mic with its effects, then plays them back so you hear yourself as others do."
            : "Start audio to run a sound check.";
    }

    /// <summary>A hint when the recording was very quiet or reached full scale; null when the level looks fine.</summary>
    public static string? LevelNote(float? peakDb) => peakDb switch
    {
        null => "yap heard nothing. Check the mic's mute switch and the input you chose.",
        < QuietDb => $"Your voice peaked at {peakDb:0} dB, which is quiet. Raise the mic's gain or add a Gain effect.",
        > LoudDb => "Your voice reached full scale and may distort. Lower the mic's gain or add a Limiter.",
        _ => null,
    };
}
