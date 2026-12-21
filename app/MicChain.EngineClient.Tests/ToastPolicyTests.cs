using System.Text.Json;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class ToastPolicyTests
{
    [Fact]
    public void Notifications_leave_after_about_five_seconds_and_errors_stay_until_closed()
    {
        Assert.Equal(TimeSpan.FromSeconds(5), ToastPolicy.Lifetime(ToastSeverity.Info, "Plugins resumed.", null));
        Assert.Equal(TimeSpan.FromSeconds(5), ToastPolicy.Lifetime(ToastSeverity.Warning, "Couldn't check for updates.", "Check your connection."));
        // Longer text stays a little longer, never past ten seconds.
        var longer = ToastPolicy.Lifetime(ToastSeverity.Success, new string('a', 120), null);
        Assert.True(longer > TimeSpan.FromSeconds(5) && longer <= TimeSpan.FromSeconds(10));
        Assert.Equal(TimeSpan.FromSeconds(10), ToastPolicy.Lifetime(ToastSeverity.Info, new string('a', 1000), null));
        Assert.Null(ToastPolicy.Lifetime(ToastSeverity.Error, "Audio engine", "It stopped."));
    }

    [Fact]
    public void At_most_three_show_and_the_oldest_that_would_leave_anyway_makes_room()
    {
        Assert.Equal(-1, ToastPolicy.Evict([ToastSeverity.Info, ToastSeverity.Info]));
        Assert.Equal(0, ToastPolicy.Evict([ToastSeverity.Info, ToastSeverity.Warning, ToastSeverity.Success]));
        // Errors wait to be closed, so they are kept over newer messages that would leave.
        Assert.Equal(1, ToastPolicy.Evict([ToastSeverity.Error, ToastSeverity.Info, ToastSeverity.Error]));
        // Only errors: the oldest goes.
        Assert.Equal(0, ToastPolicy.Evict([ToastSeverity.Error, ToastSeverity.Error, ToastSeverity.Error]));
    }

    [Fact]
    public void Screen_readers_hear_the_severity_when_it_matters_then_the_text()
    {
        Assert.Equal("Plugins resumed.", ToastPolicy.Announcement(new(ToastSeverity.Success, "Plugins resumed.")));
        Assert.Equal("Warning: Couldn't check for updates.. Check your connection.".Replace("..", "."),
            ToastPolicy.Announcement(new(ToastSeverity.Warning, "Couldn't check for updates", "Check your connection.")));
        Assert.Equal("Error: Audio engine. It stopped.", ToastPolicy.Announcement(new(ToastSeverity.Error, "Audio engine", "It stopped.")));
    }

    [Theory]
    [InlineData("Couldn’t mute your mic. Check the connection.", ToastSeverity.Warning)]
    [InlineData("Could not open Windows sound settings.", ToastSeverity.Warning)]
    [InlineData("Can't load that plugin.", ToastSeverity.Warning)]
    [InlineData("Loaded voice. Device, monitor volume and mute settings were preserved.", ToastSeverity.Info)]
    [InlineData("Chain applied. Audio devices stayed open.", ToastSeverity.Info)]
    public void A_plain_message_is_a_warning_when_it_says_something_failed(string text, ToastSeverity severity)
    {
        Assert.Equal(severity, ToastPolicy.FromMessage(text));
    }

    [Fact]
    public void Windows_notifications_are_off_unless_turned_on_and_older_preferences_load()
    {
        var old = JsonSerializer.Deserialize("{\"Theme\":\"Light\",\"AutoUpdate\":true}", UiJsonContext.Default.UiPreferences)!;
        Assert.False(old.WindowsNotifications);
        Assert.False(new UiPreferences().WindowsNotifications);
        var saved = JsonSerializer.Serialize(new UiPreferences { WindowsNotifications = true }, UiJsonContext.Default.UiPreferences);
        Assert.True(JsonSerializer.Deserialize(saved, UiJsonContext.Default.UiPreferences)!.WindowsNotifications);
        Assert.True(UiPreferences.Normalize(new UiPreferences { WindowsNotifications = true }, acrylicSupported: true).WindowsNotifications);
    }
}
