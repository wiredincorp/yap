using System.Globalization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// The input meter's speaking-level target band, and "talk for 5 seconds": turning the
/// engine's level reading into a gain suggestion in plain words (roadmap F2). It only
/// suggests. The gain is the mic's own, before yap: the interface's knob or the Windows
/// recording level, which yap never changes. The user applies it.
/// </summary>
public static class GainHint
{
    /// <summary>The engine capability behind "talk for 5 seconds".</summary>
    public const string Capability = "level.check.v1";

    /// <summary>
    /// Where the input meter's peaks should sit when you talk normally, in dBFS. Low enough
    /// to leave room for laughing and shouting, high enough to stay well clear of the noise.
    /// </summary>
    public const double TargetLowDb = -18;
    public const double TargetHighDb = -10;

    /// <summary>The middle of the band, which a suggestion aims the typical speaking peak at.</summary>
    public const double TargetDb = (TargetLowDb + TargetHighDb) / 2;

    /// <summary>A suggestion never pushes the loudest peak heard above this.</summary>
    public const double LoudestCeilingDb = -6;

    /// <summary>At or above this, the mic clipped before yap got it.</summary>
    public const double ClipDb = -0.5;

    /// <summary>Changes smaller than this are not worth making.</summary>
    public const int SmallestChangeDb = 2;

    /// <summary>
    /// The room between words is worth mentioning above this, in dBFS: more gain raises it
    /// too, and Noise suppression can take it down.
    /// </summary>
    public const double NoisyRoomDb = -50;

    /// <summary>How long the check listens, for the button and the countdown.</summary>
    public const int CheckSeconds = 5;

    /// <summary>The meter's tooltip: what the band means.</summary>
    public static string BandHelp =>
        $"The shaded band is where your voice should peak when you talk normally: {Db(TargetLowDb)} to {Db(TargetHighDb)} dB, "
        + "before any effect.";

    public enum Verdict
    {
        /// <summary>Too little talking was heard to say.</summary>
        NoSpeech,
        /// <summary>Speaking peaks are in the band.</summary>
        Good,
        /// <summary>Turn the mic's gain up by <see cref="Suggestion.ChangeDb"/>.</summary>
        Raise,
        /// <summary>Turn the mic's gain down by <see cref="Suggestion.ChangeDb"/> (a negative number).</summary>
        Lower,
        /// <summary>Quiet on average but with loud peaks: gain can't fix that, a compressor can.</summary>
        Uneven,
        /// <summary>The check did not finish.</summary>
        Failed,
    }

    /// <param name="ChangeDb">Whole decibels to change the mic's gain by; 0 when none.</param>
    /// <param name="OffersSoundSettings">Whether a link to the Windows recording level helps.</param>
    public sealed record Suggestion(Verdict Verdict, int ChangeDb, string Title, string Detail, bool OffersSoundSettings);

    /// <summary>What to tell the user once a check has finished.</summary>
    public static Suggestion Suggest(LevelReading reading)
    {
        if (reading.Error is { Length: > 0 } error)
        {
            return new(Verdict.Failed, 0, "The check didn't finish", $"{error.TrimEnd('.')}. Start audio and try again.", false);
        }
        if (reading.SpeechPeakDb is not { } speechPeak || reading.LoudestDb is not { } loudestPeak)
        {
            return new(Verdict.NoSpeech, 0, "yap didn't hear enough talking",
                "Check that this is the mic you talk into and that it isn't muted, then try again and keep talking for the whole "
                + $"{CheckSeconds} seconds.", true);
        }
        double speech = speechPeak, loudest = loudestPeak;
        var level = $"Your voice peaked around {Db(speech)} dB";
        var room = Room(reading);
        if (loudest >= ClipDb)
        {
            // Bring the loudest peak back under the ceiling, and never by less than the
            // speaking level would ask for.
            var down = Math.Min(Whole(Math.Min(LoudestCeilingDb - loudest, TargetDb - speech)), -SmallestChangeDb);
            var uneven = speech + down < TargetLowDb
                ? " Your voice will then sit below the band: add a Compressor to bring it back up evenly."
                : "";
            return new(Verdict.Lower, down, $"Turn your mic down about {-down} dB",
                $"{level}, and the loudest part clipped. Clipping happens before yap, so no effect can undo it: "
                + $"turn the gain down on your interface or mic, or lower the mic's level in Windows sound settings.{uneven}", true);
        }
        // Inside the band is fine as it is, unless the loudest peaks come close to clipping.
        // Outside it, aim for the middle, without pushing the loudest peak past the ceiling.
        var inBand = speech >= TargetLowDb && speech <= TargetHighDb;
        var change = inBand
            ? loudest > LoudestCeilingDb ? Math.Max(LoudestCeilingDb - loudest, TargetLowDb - speech) : 0
            : Math.Min(TargetDb - speech, LoudestCeilingDb - loudest);
        var steps = Whole(change);
        if (speech < TargetLowDb && steps < SmallestChangeDb)
        {
            return new(Verdict.Uneven, 0, "Quiet, with loud peaks",
                $"{level}, below the target band, but your loudest sounds already reach {Db(loudest)} dB, so more gain would clip them. "
                + $"Leave the gain as it is and add a Compressor, which evens the level out.{room}", false);
        }
        if (Math.Abs(steps) < SmallestChangeDb)
        {
            return new(Verdict.Good, 0, "Your level is good",
                $"{level}, inside the target band. Leave the gain as it is.{room}", false);
        }
        if (steps > 0)
        {
            return new(Verdict.Raise, steps, $"Turn your mic up about {steps} dB",
                $"{level}, below the target band. Turn the gain up on your interface or mic, or raise the mic's level in Windows sound settings. "
                + $"If it's already at the top, add a Gain effect of +{steps} dB at the start of your chain instead.{room}", true);
        }
        var why = inBand
            ? $"{level}, inside the target band, but your loudest sounds reach {Db(loudest)} dB, close to clipping."
            : $"{level}, above the target band, leaving little room before it clips.";
        return new(Verdict.Lower, steps, $"Turn your mic down about {-steps} dB",
            $"{why} Turn the gain down on your interface or mic, or lower the mic's level in Windows sound settings.", true);
    }

    /// <summary>The button's text while listening: a countdown from <see cref="CheckSeconds"/>.</summary>
    public static string Listening(float progress) =>
        $"Keep talking… {Math.Max(1, (int)Math.Ceiling(CheckSeconds * (1 - Math.Clamp(progress, 0, 1))))}";

    /// <summary>
    /// A note on a loud room, when the check heard gaps between words to measure it in.
    /// More gain raises the room with the voice.
    /// </summary>
    private static string Room(LevelReading reading) =>
        reading is { FloorDb: { } floor, SpeechPeakDb: { } speech } && floor > NoisyRoomDb && speech - floor >= 10
            ? $" Between words the room reads {Db(floor)} dB; Noise suppression can take that down."
            : "";

    private static int Whole(double db) => (int)Math.Round(db, MidpointRounding.AwayFromZero);

    /// <summary>A whole number of dB with a real minus sign, never "−0".</summary>
    private static string Db(double db) =>
        (Math.Round(db, MidpointRounding.AwayFromZero) + 0.0).ToString("0", CultureInfo.InvariantCulture).Replace("-", "−");
}
