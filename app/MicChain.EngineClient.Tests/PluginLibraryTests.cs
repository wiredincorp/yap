using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class PluginLibraryTests
{
    private const string Shell = @"C:\Program Files\Common Files\VST3\WaveShell1-VST3 14.0_x64.vst3";

    private static PluginCatalogEntry Waves(string name, string classId, string sub = "Fx|Dynamics") =>
        new(Shell, classId, name, "Waves", sub);

    [Fact]
    public void A_library_file_missing_a_list_loads_it_empty()
    {
        var state = System.Text.Json.JsonSerializer.Deserialize("""{"favorites":["a"]}""", ShelfJson.Default.PluginShelfState)!;
        Assert.Equal(["a"], state.Favorites);
        Assert.Empty(state.Hidden);
        Assert.Empty(state.Recent);
        Assert.Empty(state.New);
    }

    [Fact]
    public void Mono_and_stereo_builds_are_one_plugin_that_adds_the_voice_friendly_build_first()
    {
        var groups = PluginLibrary.Group([
            Waves("CLA-76 Mono", "A"), Waves("CLA-76 Stereo", "B"),
            Waves("Reel ADT Mono", "C", "Fx|Modulation"), Waves("Reel ADT Stereo", "D", "Fx|Modulation"), Waves("Reel ADT Mono/Stereo", "E", "Fx|Modulation"),
            new(@"C:\x\soothe2_x64.vst3", "F", "soothe2", "oeksound", "Fx|Restoration"),
        ]);
        Assert.Equal(["CLA-76", "Reel ADT", "soothe2"], groups.Select(g => g.Name));
        Assert.Equal(["Stereo", "Mono"], groups[0].Variants.Select(v => v.Label));
        Assert.Equal(["Mono in, stereo out", "Stereo", "Mono"], groups[1].Variants.Select(v => v.Label));
        Assert.Equal("E", groups[1].Preferred.Entry.ClassId);
        Assert.Equal("Standard", Assert.Single(groups[2].Variants).Label);
        // Favorites and hiding follow the plugin, whichever build it was saved from.
        Assert.Equal(PluginLibrary.GroupKey(Waves("CLA-76 Mono", "A")), PluginLibrary.GroupKey(Waves("CLA-76 Stereo", "B")));
    }

    [Theory]
    [InlineData("H-Reverb Stereo/5.1", true)]
    [InlineData("IR360 sound field 5.0", true)]
    [InlineData("DTS Neural DownMix 7.1 to Stereo 7.1", true)]
    [InlineData("B360 AmbiX-FuMa Quad", true)]
    [InlineData("B360 Mono/Quad", true)]
    [InlineData("CLA-76 Stereo", false)]
    [InlineData("DTS Neural Mono2Stereo Mono/Stereo", false)]
    [InlineData("Auto-Tune Pro", false)]
    public void Surround_builds_are_recognised_by_their_speaker_format(string name, bool surround) =>
        Assert.Equal(surround, PluginLibrary.IsSurround(Waves(name, "X", "Fx|Surround")));

    [Fact]
    public void A_name_that_is_only_a_layout_word_is_not_split()
    {
        Assert.Equal(("Stereo", null), PluginLibrary.SplitLayout("Stereo"));
        Assert.Equal(("Mono2Stereo", null), PluginLibrary.SplitLayout("Mono2Stereo"));
        Assert.Equal(("API-2500", "Mono"), PluginLibrary.SplitLayout("API-2500 Mono"));
    }

    [Fact]
    public void Search_covers_vendor_category_variant_and_file()
    {
        var group = PluginLibrary.Group([Waves("CLA-76 Mono", "A"), Waves("CLA-76 Stereo", "B")])[0];
        Assert.True(PluginLibrary.Matches(group, PluginLibrary.Words("waves dyn")));
        Assert.True(PluginLibrary.Matches(group, PluginLibrary.Words("cla mono")));
        Assert.True(PluginLibrary.Matches(group, PluginLibrary.Words("waveshell1")));
        Assert.False(PluginLibrary.Matches(group, PluginLibrary.Words("reverb")));
        Assert.Equal("Dynamics · Mastering", PluginLibrary.Category("Fx|Dynamics|Mastering"));
        Assert.Equal("Effect", PluginLibrary.Category("Fx"));
    }

    [Fact]
    public void Favorites_hidden_and_recent_stay_consistent()
    {
        var state = new PluginShelfState().WithFavorite("A", true).WithHidden("B", true);
        Assert.True(state.IsFavorite("A"));
        // Hiding a favorite takes it out of favorites; favoriting a hidden one shows it again.
        state = state.WithHidden("A", true);
        Assert.False(state.IsFavorite("A"));
        state = state.WithFavorite("B", true);
        Assert.False(state.IsHidden("B"));
        Assert.True(state.IsFavorite("B"));
        for (var i = 0; i < 10; i++) { state = state.WithUsed($"P{i}"); }
        state = state.WithUsed("P3");
        Assert.Equal(["P3", "P9", "P8", "P7", "P6", "P5"], state.Recent);
    }

    [Fact]
    public void A_scan_marks_plugins_new_only_when_there_was_a_library_before()
    {
        var first = new PluginShelfState().WithScan([], ["A", "B"]);
        Assert.Empty(first.New);
        var second = first.WithScan(["A", "B"], ["A", "B", "C", "C"]);
        Assert.Equal(["C"], second.New);
        Assert.False(second.WithUsed("C").IsNew("C"));
    }

    [Theory]
    [InlineData(1, "Error: The system cannot find the path specified. (os error 3)", "is missing a file it needs. Reinstalling the plugin usually fixes this")]
    [InlineData(1, "LoadLibrary failed: The specified module could not be found. (os error 126)", "needs a DLL that is not installed, often a Visual C++ runtime. Reinstalling the plugin usually fixes this")]
    [InlineData(1, "No Windows x64 VST3 module in bundle", "has no 64-bit Windows build inside its bundle")]
    [InlineData(1, "%1 is not a valid Win32 application. (os error 193)", "is not a 64-bit Windows plugin, so yap cannot load it")]
    [InlineData(-1073741819, "", "crashed while opening (it read memory it does not own)")]
    [InlineData(-1073741515, "", "needs a DLL that is not installed, often a Visual C++ runtime. Reinstalling the plugin usually fixes this")]
    [InlineData(-1073740791, "", "crashed while opening (it stopped itself after a memory error)")]
    [InlineData(2, "first line\nFactory information unavailable\n", "could not be opened: Factory information unavailable")]
    [InlineData(7, "", "could not be opened (exit code 7)")]
    public void Scan_failures_say_what_happened_and_what_helps(int exitCode, string error, string expected) =>
        Assert.Equal(expected, PluginScanProblem.Describe(exitCode, error));

    [Fact]
    public void Unchanged_files_are_reused_and_leftover_folders_are_not_plugins()
    {
        var root = Directory.CreateTempSubdirectory("yap-scan-").FullName;
        try
        {
            var single = Path.Combine(root, "Effect.vst3");
            File.WriteAllText(single, "module");
            var bundle = Path.Combine(root, "Bundle.vst3");
            Directory.CreateDirectory(Path.Combine(bundle, "Contents", "x86_64-win"));
            File.WriteAllText(Path.Combine(bundle, "Contents", "x86_64-win", "Bundle.vst3"), "module");
            // What an uninstaller leaves: the folder, its icon and desktop.ini, no module.
            var leftover = Path.Combine(root, "Gone.vst3");
            Directory.CreateDirectory(leftover);
            File.WriteAllText(Path.Combine(leftover, "desktop.ini"), "");

            Assert.Equal(single, PluginScanCache.Module(single));
            Assert.EndsWith(@"x86_64-win\Bundle.vst3", PluginScanCache.Module(bundle));
            Assert.Null(PluginScanCache.Module(leftover));
            Assert.Null(PluginScanCache.Stamp(leftover));

            var stamp = PluginScanCache.Stamp(single)!;
            var entry = new PluginCatalogEntry(single, "A", "Effect", "Vendor", "Fx");
            var cache = PluginScanCache.Index([
                new(single, stamp, [entry], null),
                new(bundle, "old", [], null),
                new(Path.Combine(root, "Broken.vst3"), "same", [], "crashed"),
                new(Path.Combine(root, "Uninstalled.vst3"), "x", [], null),
            ]);
            Assert.Same(entry, PluginScanCache.Reusable(cache, single, stamp)!.Effects[0]);
            Assert.Null(PluginScanCache.Reusable(cache, bundle, PluginScanCache.Stamp(bundle)!));

            var (changed, removed) = PluginScanCache.Compare(cache, [
                (single, stamp), (bundle, PluginScanCache.Stamp(bundle)), (leftover, null),
                (Path.Combine(root, "Broken.vst3"), "same"), (Path.Combine(root, "Fresh.vst3"), "new"),
            ]);
            Assert.Equal([bundle, Path.Combine(root, "Fresh.vst3")], changed);
            Assert.Equal([Path.Combine(root, "Uninstalled.vst3")], removed);
        }
        finally { Directory.Delete(root, recursive: true); }
    }
}
