using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>The gain lock: the line under its switch, and how its state and setting travel.</summary>
public sealed class GainLockTests
{
    private static readonly AudioSettings Settings = new(true, "{mic}", null, 0, 0, false, true);

    [Fact]
    public void The_gain_lock_line_is_empty_while_it_is_off()
    {
        Assert.Equal(string.Empty, AudioNotices.GainLockStatus(Settings, null, null));
        Assert.Equal(string.Empty, AudioNotices.GainLockStatus(Settings, new GainLockState("{mic}", 0.5f), "Mic"));
    }

    [Fact]
    public void The_gain_lock_line_says_what_it_holds_and_how_often_it_put_the_level_back()
    {
        var on = Settings with { GainLock = true };
        Assert.Equal("Holds the level while yap's microphone is on.", AudioNotices.GainLockStatus(on, null, null));
        Assert.Equal("Holds the level while yap's microphone is on.", AudioNotices.GainLockStatus(on, new GainLockState(), null));
        Assert.Equal("Reading the input's level…", AudioNotices.GainLockStatus(on, new GainLockState("{mic}"), "Mic"));
        Assert.Equal("Holding 72% on Mic | Line 1/2 (Audient EVO8).",
            AudioNotices.GainLockStatus(on, new GainLockState("{mic}", 0.72f), "Mic | Line 1/2 (Audient EVO8)"));
        Assert.Equal("Holding 50%. Put back once, from 31%.",
            AudioNotices.GainLockStatus(on, new GainLockState("{mic}", 0.5f, 1, 0.305f), null));
        Assert.Equal("Holding 50% on Mic. Put back 4 times, last from 100%.",
            AudioNotices.GainLockStatus(on, new GainLockState("{mic}", 0.5f, 4, 1f), "Mic"));
        Assert.Equal("Cannot hold the level: could not set the input's level: Access is denied. (0x80070005).",
            AudioNotices.GainLockStatus(on, new GainLockState("{mic}", 0.5f, 4, 1f, "could not set the input's level: Access is denied. (0x80070005)"), "Mic"));
    }

    [Fact]
    public void Gain_lock_state_and_settings_read_from_the_engine_and_older_engines_lack_them()
    {
        var json = """
            {"status":"running","error":null,"settings":{"enabled":true,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"gainDb":0,"muted":false,"lowLatency":true,"gainLock":true,
             "gainLockLevel":{"deviceId":"{mic}","level":0.64}},
             "streams":null,"gainLock":{"deviceId":"{mic}","level":0.64,"restores":2,"lastRestoredFrom":0.2,"error":null}}
            """;
        var state = System.Text.Json.JsonSerializer.Deserialize(json, EngineJsonContext.Default.AudioState)!;
        Assert.True(state.Settings.GainLock);
        Assert.Equal(new HeldLevel("{mic}", 0.64f), state.Settings.GainLockLevel);
        Assert.Equal(new GainLockState("{mic}", 0.64f, 2, 0.2f), state.GainLock);

        var older = System.Text.Json.JsonSerializer.Deserialize("""
            {"status":"stopped","error":null,"settings":{"enabled":false,"captureDeviceId":null,"renderDeviceId":null,
             "captureChannel":null,"gainDb":0,"muted":true,"lowLatency":true},"streams":null}
            """, EngineJsonContext.Default.AudioState)!;
        Assert.False(older.Settings.GainLock);
        Assert.Null(older.GainLock);
    }

    [Fact]
    public void The_gain_lock_is_sent_only_when_set()
    {
        var without = System.Text.Json.JsonSerializer.Serialize(new AudioConfiguration(null, null, null, 0, false, true),
            EngineJsonContext.Default.AudioConfiguration);
        Assert.DoesNotContain("gainLock", without);
        var with = System.Text.Json.JsonSerializer.Serialize(new AudioConfiguration(null, null, null, 0, false, true, GainLock: true),
            EngineJsonContext.Default.AudioConfiguration);
        Assert.Contains("\"gainLock\":true", with);
    }
}
