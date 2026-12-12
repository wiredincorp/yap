namespace MicChain.App;

/// <summary>
/// The setup guide's decisions that do not need a window, so they can be tested:
/// when it opens by itself, and what its mic test leaves behind. See docs/ONBOARDING.md.
/// </summary>
public static class OnboardingFlow
{
    public const int Welcome = 0, Microphone = 1, Sound = 2, OtherApps = 3, Done = 4;

    /// <summary>
    /// The guide opens by itself only on a fresh install: <see cref="UiPreferences.Load(string, bool)"/>
    /// marks one with <c>SetupGuideSeen = false</c>. A ui.json from an older yap has no
    /// value, which loads as seen, so existing users are not sent through it.
    /// </summary>
    public static bool OpensAtStart(UiPreferences preferences) => preferences.SetupGuideSeen == false;

    public static string SummaryTitle(bool connected, bool inputHeard, bool routed, bool verified) =>
        !connected ? "Reconnect your microphone"
        : !inputHeard ? "Check your microphone"
        : !routed ? "Connect to other apps"
        : !verified ? "Check your virtual microphone"
        : "Your microphone is ready";

    /// <summary>
    /// The mic test mutes yap's output first unless it goes to a virtual cable: on a new
    /// install the output is Windows' default speakers, and the test must not play your
    /// voice out loud. The meter and the monitor still work while muted.
    /// </summary>
    public static bool MuteForTest(bool outputIsCable, bool muted) => !outputIsCable && !muted;

    /// <summary>What finishing or skipping the guide undoes of its own mic test.</summary>
    /// <param name="startedAudio">The guide started audio for its test.</param>
    /// <param name="mutedForTest">The guide turned Mute output on for its test.</param>
    /// <param name="outputIsCable">yap now sends to a virtual cable, so other apps hear it.</param>
    /// <param name="running">Audio is on now.</param>
    /// <param name="muted">Mute output is on now.</param>
    public static TestCleanup Cleanup(bool startedAudio, bool mutedForTest, bool outputIsCable, bool running, bool muted) =>
        // With a cable in use, audio is what the user set up: other apps hear them. Routing
        // to the cable already unmuted it, and a mute they chose since is theirs to keep.
        outputIsCable ? new(false, false)
        : new(startedAudio && running, mutedForTest && muted);

    /// <summary>The one line on the last step that says what <see cref="Cleanup"/> will do.</summary>
    public static string FinishNote(bool startedAudio, bool outputIsCable) =>
        outputIsCable ? "yap keeps running after you finish. Select the virtual microphone in each app."
        : startedAudio ? "Finishing stops the mic test. Press play in the footer when you want yap on."
        : string.Empty;

    public readonly record struct TestCleanup(bool StopAudio, bool Unmute);
}
