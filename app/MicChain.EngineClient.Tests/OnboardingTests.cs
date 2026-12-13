using MicChain.App;
using Xunit;
namespace MicChain.EngineClient.Tests;

/// <summary>When the setup guide opens by itself, and what its mic test leaves behind (docs/ONBOARDING.md).</summary>
public sealed class OnboardingTests : IDisposable
{
    private readonly string _folder = Path.Combine(Path.GetTempPath(), "yap-onboarding-" + Guid.NewGuid().ToString("N"));
    private string UiJson => Path.Combine(_folder, "MicChain", "ui.json");

    [Theory]
    [InlineData(false, false, false, false, "Reconnect your microphone")]
    [InlineData(true, false, false, false, "Check your microphone")]
    [InlineData(true, true, false, false, "Connect to other apps")]
    [InlineData(true, true, false, true, "Connect to other apps")]
    [InlineData(true, true, true, false, "Check your virtual microphone")]
    [InlineData(true, true, true, true, "Your microphone is ready")]
    public void Completion_requires_a_signal_and_a_verified_current_route(bool connected, bool signal, bool routed, bool verified, string title)
        => Assert.Equal(title, OnboardingFlow.SummaryTitle(connected, signal, routed, verified));

    [Theory]
    [InlineData(1, 1)]
    [InlineData(3, 3)]
    [InlineData(4, null)]
    [InlineData(-1, null)]
    public void Only_actionable_steps_can_resume(int saved, int? expected)
    {
        var prefs = LoadWith($"{{\"SetupGuideSeen\":true,\"SetupStep\":{saved}}}");
        Assert.Equal(expected, prefs.SetupStep);
        Assert.False(OnboardingFlow.OpensAtStart(prefs));
    }

    public void Dispose()
    {
        if (Directory.Exists(_folder)) { Directory.Delete(_folder, recursive: true); }
    }

    private UiPreferences LoadWith(string? json)
    {
        if (json is not null)
        {
            Directory.CreateDirectory(Path.GetDirectoryName(UiJson)!);
            File.WriteAllText(UiJson, json);
        }
        return UiPreferences.Load(UiJson, acrylicSupported: true);
    }

    [Fact]
    public void A_fresh_install_without_ui_json_opens_the_guide()
    {
        var preferences = LoadWith(null);
        Assert.False(preferences.SetupGuideSeen);
        Assert.True(OnboardingFlow.OpensAtStart(preferences));
    }

    [Fact]
    public void A_folder_with_only_the_engines_settings_is_still_a_fresh_install()
    {
        // The engine starts before the window and may write settings.json first.
        Directory.CreateDirectory(Path.GetDirectoryName(UiJson)!);
        File.WriteAllText(Path.Combine(_folder, "MicChain", "settings.json"), """{"version":1}""");
        Assert.True(OnboardingFlow.OpensAtStart(LoadWith(null)));
    }

    [Theory]
    [InlineData("""{"Theme":"Light","Width":1000,"Height":700}""")]
    [InlineData("{}")]
    [InlineData("""{"SetupGuideSeen":null}""")]
    public void An_existing_users_ui_json_from_before_the_guide_does_not_open_it(string json)
    {
        var preferences = LoadWith(json);
        Assert.True(preferences.SetupGuideSeen);
        Assert.False(OnboardingFlow.OpensAtStart(preferences));
    }

    [Fact]
    public void A_fresh_install_whose_guide_never_opened_still_opens_it()
    {
        Assert.True(OnboardingFlow.OpensAtStart(LoadWith("""{"SetupGuideSeen":false}""")));
    }

    [Fact]
    public void A_guide_already_seen_does_not_open_again()
    {
        Assert.False(OnboardingFlow.OpensAtStart(LoadWith("""{"SetupGuideSeen":true,"Theme":"Dark"}""")));
    }

    [Fact]
    public void An_unreadable_ui_json_keeps_the_guide_closed()
    {
        var preferences = LoadWith("{ not json");
        Assert.False(OnboardingFlow.OpensAtStart(preferences));
        Assert.Equal("Dark", preferences.Theme);
    }

    [Fact]
    public void Seeing_the_guide_is_saved_and_survives_a_restart()
    {
        var first = LoadWith(null);
        Assert.True(OnboardingFlow.OpensAtStart(first));
        (first with { SetupGuideSeen = true }).Save(UiJson);
        Assert.False(OnboardingFlow.OpensAtStart(UiPreferences.Load(UiJson, acrylicSupported: true)));
    }

    [Fact]
    public void Migrating_an_old_file_keeps_its_other_settings()
    {
        var preferences = LoadWith("""{"Theme":"Light","Tint":"#5AA9E6","Width":1000,"Height":700,"CableHintDismissed":true}""");
        Assert.Equal("Light", preferences.Theme);
        Assert.Equal("#5AA9E6", preferences.Tint);
        Assert.True(preferences.CableHintDismissed);
        Assert.True(preferences.AutoUpdate);
        Assert.True(preferences.SetupGuideSeen);
    }

    [Theory]
    [InlineData(false, false, true)]  // speakers, not muted: mute for the test
    [InlineData(false, true, false)]  // already muted: nothing to do, and nothing to undo later
    [InlineData(true, false, false)]  // a virtual cable: other apps should hear the test
    public void The_mic_test_mutes_only_an_output_that_is_not_a_cable(bool cable, bool muted, bool expected) =>
        Assert.Equal(expected, OnboardingFlow.MuteForTest(cable, muted));

    [Fact]
    public void Finishing_without_a_cable_stops_the_test_and_undoes_its_mute()
    {
        var cleanup = OnboardingFlow.Cleanup(startedAudio: true, mutedForTest: true, outputIsCable: false, running: true, muted: true);
        Assert.True(cleanup.StopAudio);
        Assert.True(cleanup.Unmute);
    }

    [Fact]
    public void Finishing_with_a_cable_in_use_keeps_yap_running_as_set_up()
    {
        var cleanup = OnboardingFlow.Cleanup(startedAudio: true, mutedForTest: true, outputIsCable: true, running: true, muted: false);
        Assert.False(cleanup.StopAudio);
        Assert.False(cleanup.Unmute);
    }

    [Fact]
    public void Finishing_leaves_audio_and_mute_the_guide_did_not_change()
    {
        var cleanup = OnboardingFlow.Cleanup(startedAudio: false, mutedForTest: false, outputIsCable: false, running: true, muted: true);
        Assert.False(cleanup.StopAudio);
        Assert.False(cleanup.Unmute);
    }

    [Fact]
    public void A_mute_turned_off_since_the_test_is_not_touched()
    {
        var cleanup = OnboardingFlow.Cleanup(startedAudio: true, mutedForTest: true, outputIsCable: false, running: false, muted: false);
        Assert.False(cleanup.StopAudio);
        Assert.False(cleanup.Unmute);
    }

    [Fact]
    public void The_last_step_says_what_finishing_does()
    {
        Assert.Contains("keeps running", OnboardingFlow.FinishNote(startedAudio: true, outputIsCable: true));
        Assert.Contains("stops the mic test", OnboardingFlow.FinishNote(startedAudio: true, outputIsCable: false));
        Assert.Empty(OnboardingFlow.FinishNote(startedAudio: false, outputIsCable: false));
    }
}
