using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class PluginFilterTests
{
    private static readonly string[] Standard = [@"C:\Program Files\Common Files\VST3", @"C:\Program Files\VSTPlugins"];

    private static PluginCatalogEntry Entry(string path, string name, string vendor, string sub, string classId = "ABCD") =>
        new(path, classId, name, vendor, sub);

    private static IReadOnlyList<PluginGroup> Library() => PluginLibrary.Group([
        Entry(@"C:\Program Files\Common Files\VST3\soothe2.vst3", "soothe2", "oeksound", "Fx|Restoration"),
        Entry(@"C:\Program Files\Common Files\VST3\FabFilter\Pro-Q 4.vst3", "Pro-Q 4", "FabFilter", "Fx|EQ"),
        Entry(@"D:\Plugins\Extra\RC-20 Retro Color.vst3", "RC-20 Retro Color", "XLN Audio", "Fx|Distortion|Modulation"),
        // A VST2 module: the engine gives it a class ID that starts with "VST2" in ASCII.
        Entry(@"C:\Program Files\VSTPlugins\OldComp.dll", "OldComp", "", "", "56535432AABBCCDD"),
    ]);

    [Fact]
    public void Added_folders_are_kept_one_per_line_without_repeats_or_standard_folders()
    {
        var text = PluginFolders.WithFolder("", @"D:\Plugins", Standard);
        text = PluginFolders.WithFolder(text, @"d:\plugins\", Standard);
        text = PluginFolders.WithFolder(text, @"C:\Program Files\Common Files\VST3", Standard);
        Assert.Equal(@"D:\Plugins", text);
        text = PluginFolders.WithFolder(text, @"E:\More", Standard);
        Assert.Equal([@"D:\Plugins", @"E:\More"], PluginFolders.Parse(text));
        Assert.Equal([@"E:\More"], PluginFolders.Parse(PluginFolders.WithoutFolder(text, @"D:\PLUGINS")));
        // The old free-text format still reads: blank lines, Windows line ends and repeats.
        Assert.Equal([@"D:\A", @"D:\B"], PluginFolders.Parse("D:\\A\r\n\r\n  D:\\B \nd:\\a\\\n"));
    }

    [Fact]
    public void Folders_list_standard_ones_first_and_contain_only_their_own_files()
    {
        var all = PluginFolders.All(@"D:\Plugins", Standard);
        Assert.Equal([true, true, false], all.Select(f => f.Standard));
        Assert.Equal(@"Common Files\VST3", all[0].Label);
        Assert.Equal(("VST3", @"Program Files\Common Files"), PluginFolders.Split(all[0].Path));
        Assert.Equal(("Plugins", "D:"), PluginFolders.Split(@"D:\Plugins\"));
        Assert.True(PluginFolders.Contains(@"D:\Plugins", @"D:\Plugins\Extra\a.vst3"));
        Assert.True(PluginFolders.Contains(@"D:\Plugins\", @"d:/plugins/a.vst3"));
        // A sibling whose name starts the same is not inside.
        Assert.False(PluginFolders.Contains(@"D:\Plugins", @"D:\Plugins2\a.vst3"));
    }

    [Fact]
    public void Categories_come_from_sub_categories_without_layout_words()
    {
        Assert.Equal(["Distortion", "Modulation"], PluginFilter.Categories("Fx|Distortion|Modulation|Stereo"));
        Assert.Equal(["EQ"], PluginFilter.Categories("Fx|Eq"));
        Assert.Equal(["Pitch Shift"], PluginFilter.Categories("Fx|pitch shift"));
        Assert.Equal([PluginFilter.Uncategorized], PluginFilter.Categories("Fx"));
        Assert.Equal([PluginFilter.Uncategorized], PluginFilter.Categories(""));
        Assert.Equal("Dynamics", PluginFilter.Category(EffectKind.Compressor));
        Assert.Equal("EQ", PluginFilter.Category(EffectKind.Equalizer));
    }

    [Fact]
    public void Filters_narrow_by_folder_type_vendor_and_category()
    {
        var library = Library();
        var shelf = new PluginShelfState { Favorites = [library.Single(g => g.Name == "soothe2").Key] };
        string[] Names(EffectFilter filter) => library.Where(g => PluginFilter.Matches(g, filter, shelf)).Select(g => g.Name).ToArray();

        Assert.Equal(4, Names(new EffectFilter()).Length);
        Assert.Equal(["Pro-Q 4", "soothe2"], Names(new EffectFilter(Folder: Standard[0])));
        Assert.Equal(["RC-20 Retro Color"], Names(new EffectFilter(Folder: @"D:\Plugins")));
        Assert.Empty(Names(new EffectFilter(Folder: PluginFilter.BuiltInFolder)));
        Assert.Equal(["OldComp"], Names(new EffectFilter(Source: EffectSource.Vst2)));
        Assert.Equal(3, Names(new EffectFilter(Source: EffectSource.Vst3)).Length);
        Assert.Empty(Names(new EffectFilter(Source: EffectSource.BuiltIn)));
        Assert.Equal(["soothe2"], Names(new EffectFilter(Source: EffectSource.Favorites)));
        Assert.Equal(["OldComp"], Names(new EffectFilter(Vendor: PluginFilter.UnknownVendor)));
        Assert.Equal(["RC-20 Retro Color"], Names(new EffectFilter(Category: "Modulation")));
        Assert.Equal(["Pro-Q 4"], Names(new EffectFilter(Folder: Standard[0], Category: "EQ")));

        // Built-ins live in no folder and come from yap.
        Assert.True(PluginFilter.Matches(EffectKind.Gate, new EffectFilter(Folder: PluginFilter.BuiltInFolder, Category: "Dynamics", Vendor: "yap")));
        Assert.False(PluginFilter.Matches(EffectKind.Gate, new EffectFilter(Folder: Standard[0])));
        Assert.False(PluginFilter.Matches(EffectKind.Gate, new EffectFilter(Source: EffectSource.Vst3)));
        Assert.False(PluginFilter.Matches(EffectKind.Gate, new EffectFilter(Category: "EQ")));
    }

    [Fact]
    public void Folder_counts_vendors_and_categories_list_what_the_library_holds()
    {
        var library = Library();
        var folders = PluginFolders.All(@"D:\Plugins", Standard);
        Assert.Equal([2, 1, 1], PluginFilter.FolderCounts(library, folders));
        Assert.Equal(["FabFilter", "oeksound", "XLN Audio", "yap", PluginFilter.UnknownVendor], PluginFilter.Vendors(library, builtIns: true));
        Assert.Equal(["Distortion", "Dynamics", "EQ", "Modulation", "Restoration", PluginFilter.Uncategorized],
            PluginFilter.AllCategories(library, [EffectKind.Limiter]));
    }
}
