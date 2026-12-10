using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>The mixer's audio notice: errors first, then an input that fell back to the default.</summary>
public sealed class AudioNoticesTests
{
    private static readonly AudioSettings Settings = new(true, "{focusrite}", null, 0, 0, false, true,
        CaptureDeviceName: "Analogue 1 + 2 (Focusrite USB Audio)");

    private static StreamInfo Stream(string name) => new("{id}", name, 48_000, 2, 480, 960, 10, true);

    [Fact]
    public void A_fallback_names_the_device_now_in_use()
    {
        var state = new AudioState(AudioStatus.Running, null, Settings,
            new PassthroughInfo(Stream("Mic | Line 1/2 (Audient EVO8)"), Stream("Speakers"), 48_000, 480),
            DeviceFallbacks: [new("capture", "Analogue 1 + 2 (Focusrite USB Audio)", false, "Focusrite is not connected.")]);

        var problem = AudioNotices.Problem(state);

        Assert.NotNull(problem);
        Assert.False(problem.Value.IsError);
        Assert.Equal("Focusrite is not connected. Now using Mic | Line 1/2 (Audient EVO8).", problem.Value.Message);
    }

    [Fact]
    public void An_error_outranks_a_fallback_and_a_quiet_state_has_no_notice()
    {
        var fallback = new DeviceFallback("capture", null, true, "Two devices.");
        Assert.Equal(("Cannot open", true), AudioNotices.Problem(
            new AudioState(AudioStatus.Recovering, "Cannot open", Settings, null, DeviceFallbacks: [fallback])));
        Assert.Equal(("Two devices.", false), AudioNotices.Problem(
            new AudioState(AudioStatus.Recovering, null, Settings, null, DeviceFallbacks: [fallback])));
        Assert.Null(AudioNotices.Problem(new AudioState(AudioStatus.Running, null, Settings, null, DeviceFallbacks: [])));
    }

    // The engine's wording (lifecycle.rs) for a device that keeps stopping soon after it starts.
    [Theory]
    [InlineData("Mic | Line 1/2 (Audient EVO8)")]
    [InlineData("Analogue 1 + 2 (Focusrite USB Audio)")]
    [InlineData("Microphone (USB Audio Device)")]
    public void A_stuck_device_of_any_driver_says_to_replug_it(string device)
    {
        var error = $"the input device '{device}' keeps stopping; unplug it and plug it back in, or switch it off and on";
        var problem = AudioNotices.Problem(new AudioState(AudioStatus.Running, error, Settings, null));
        Assert.Equal(($"{device} keeps stopping. Unplug it and plug it back in, or switch it off and on, and yap starts again by itself.", true), problem);
    }

    [Fact]
    public void Stream_notes_say_why_exclusive_mode_was_not_used()
    {
        var streams = new PassthroughInfo(Stream("EVO8") with { AsioFallback = "its buffer is too long" },
            Stream("Steam") with { ExclusiveFallback = "it would have to run at 96 kHz" }, 96_000, 960);
        Assert.Equal("ASIO not used: its buffer is too long. Output not exclusive: it would have to run at 96 kHz.",
            AudioNotices.StreamNotes(streams));
        Assert.Equal(string.Empty, AudioNotices.StreamNotes(new PassthroughInfo(Stream("a"), Stream("b"), 48_000, 480)));
    }

    [Fact]
    public void Asio_notes_name_the_driver_its_delay_and_why_one_was_declined()
    {
        var generic = new PassthroughInfo(Stream("EVO8") with { AsioDriver = "FL Studio ASIO", StreamLatencyMs = 58.98f },
            Stream("Steam"), 44_100, 256);
        Assert.Equal("Input runs on FL Studio ASIO, which reports 59 ms of input delay.", AudioNotices.StreamNotes(generic));
        var declined = new PassthroughInfo(Stream("EVO8") with
        {
            AsioTried = "Audient USB Audio ASIO Driver", AsioFallback = "its buffer of 1024 samples (10.7 ms) is no shorter than Windows' 10 ms",
        }, Stream("Steam"), 96_000, 960);
        Assert.Equal("Audient USB Audio ASIO Driver not used: its buffer of 1024 samples (10.7 ms) is no shorter than Windows' 10 ms.",
            AudioNotices.StreamNotes(declined));
        Assert.True(AudioNotices.CanRetryAsio(declined));
        Assert.False(AudioNotices.CanRetryAsio(generic));
        Assert.False(AudioNotices.CanRetryAsio(null));
        Assert.Equal("Audient USB Audio ASIO Driver", AudioNotices.AsioPanelDriver(declined, Settings));
        Assert.Equal("FL Studio ASIO", AudioNotices.AsioPanelDriver(generic, Settings));
        Assert.Contains("ASIO active · FL Studio ASIO (59 ms)", AudioNotices.CompactStreamStatus(generic));
        Assert.Contains("Audient USB Audio ASIO Driver skipped", AudioNotices.CompactStreamStatus(declined));
        Assert.Equal(string.Empty, AudioNotices.CompactStreamStatus(new PassthroughInfo(Stream("a"), Stream("b"), 48_000, 480)));
    }

    [Fact]
    public void The_asio_picker_lists_installed_drivers_after_the_inputs_own()
    {
        var choices = AudioNotices.AsioChoices(["Focusrite USB ASIO", "ASIO4ALL v2"], null);
        Assert.Equal([AudioNotices.AutomaticAsio, "ASIO4ALL v2", "Focusrite USB ASIO"], choices.Select(c => c.Value));
        // A chosen driver that was uninstalled stays visible, and is what the panel button opens.
        var gone = AudioNotices.AsioChoices(["Focusrite USB ASIO"], "FlexASIO");
        Assert.Equal("FlexASIO (not installed)", gone[^1].Label);
        Assert.Equal("FlexASIO", AudioNotices.AsioPanelDriver(null, Settings with { AsioDriver = "FlexASIO" }));
        Assert.Null(AudioNotices.AsioPanelDriver(null, Settings with { AsioDriver = "" }));
    }

    [Fact]
    public void A_missing_device_keeps_its_saved_name_in_the_picker()
    {
        Assert.Equal("Analogue 1 + 2 (Focusrite USB Audio) (not connected)",
            AudioNotices.Unavailable("Analogue 1 + 2 (Focusrite USB Audio)"));
        Assert.Equal("Selected device (unavailable)", AudioNotices.Unavailable(null));
    }
}

/// <summary>The plugin library's line for effects yap has loaded before.</summary>
public sealed class PluginCompatibilityLineTests
{
    private static PluginCompatibility Record(string path, string classId, string summary) =>
        new(path, classId, "Reel ADT", "Waves", 0, "1.0.0", 420, null, "mono in, stereo out", 2037, 48_000, null, summary);

    [Fact]
    public void A_loaded_plugin_shows_its_first_load_and_others_show_nothing()
    {
        var index = PluginCatalog.CompatibilityIndex([
            Record(@"C:\Program Files\Common Files\VST3\WaveShell.vst3", "415453565444725865656C2061647420", "loaded in 420 ms · editor fits")]);
        var entry = new PluginCatalogEntry("C:/Program Files/Common Files/VST3/WaveShell.vst3", "415453565444725865656c2061647420", "Reel ADT Mono/Stereo", "Waves", "Fx");

        Assert.Equal("First load: loaded in 420 ms · editor fits", PluginCatalog.CompatibilityLine(entry, index));
        Assert.Null(PluginCatalog.CompatibilityLine(entry with { ClassId = "00" }, index));
    }
}
