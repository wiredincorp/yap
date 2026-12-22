using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>Pad pictures, views and reordering on the soundboard.</summary>
public sealed class SoundboardPadTests : IDisposable
{
    private readonly string _folder = Path.Combine(Path.GetTempPath(), "yap-soundboard-pads-" + Guid.NewGuid().ToString("N"));
    private readonly string _outside = Path.Combine(Path.GetTempPath(), "yap-soundboard-outside-" + Guid.NewGuid().ToString("N"));

    public SoundboardPadTests()
    {
        Directory.CreateDirectory(_folder);
        Directory.CreateDirectory(_outside);
    }

    public void Dispose()
    {
        foreach (var folder in new[] { _folder, _outside })
        {
            try { Directory.Delete(folder, recursive: true); } catch (IOException) { }
        }
    }

    private string Touch(string name)
    {
        File.WriteAllBytes(Path.Combine(_folder, name), [0]);
        return name;
    }

    private string Picture(string name, int bytes = 16)
    {
        var path = Path.Combine(_outside, name);
        File.WriteAllBytes(path, new byte[bytes]);
        return path;
    }

    [Fact]
    public void A_soundboard_json_from_before_pictures_loads_and_saves_without_one()
    {
        Touch("a.wav");
        File.WriteAllText(Path.Combine(_folder, "soundboard.json"), """
            {
              "sounds": [ { "id": "1", "name": "Airhorn", "file": "a.wav", "durationMs": 3000, "startMs": 0, "endMs": null, "volume": 1 } ],
              "volume": 1
            }
            """);
        var store = SoundboardStore.Load(_folder);
        var clip = Assert.Single(store.Clips);
        Assert.Null(clip.Image);
        store.Save();
        Assert.DoesNotContain("\"image\"", File.ReadAllText(Path.Combine(_folder, "soundboard.json")));
    }

    [Fact]
    public void A_picture_is_copied_into_the_folder_and_survives_a_reload()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.Add("Airhorn", Touch("a.wav"), 3000);
        var source = Picture("horn.PNG");
        var updated = store.SetImage(clip.Id, source)!;
        Assert.NotNull(updated.Image);
        Assert.EndsWith(".png", updated.Image);
        Assert.True(File.Exists(store.ImagePathOf(updated)));
        Assert.True(File.Exists(source));

        var loaded = Assert.Single(SoundboardStore.Load(_folder).Clips);
        Assert.Equal(updated.Image, loaded.Image);
    }

    [Fact]
    public void A_new_picture_replaces_the_old_copy_and_removing_deletes_it()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.Add("Airhorn", Touch("a.wav"), 3000);
        var first = store.SetImage(clip.Id, Picture("one.jpg"))!;
        var second = store.SetImage(clip.Id, Picture("two.webp"))!;
        Assert.False(File.Exists(Path.Combine(_folder, first.Image!)));
        Assert.True(File.Exists(Path.Combine(_folder, second.Image!)));

        var bare = store.RemoveImage(clip.Id)!;
        Assert.Null(bare.Image);
        Assert.False(File.Exists(Path.Combine(_folder, second.Image!)));
        Assert.Null(Assert.Single(SoundboardStore.Load(_folder).Clips).Image);
    }

    [Fact]
    public void Removing_a_sound_deletes_its_picture_too()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.SetImage(store.Add("Airhorn", Touch("a.wav"), 3000).Id, Picture("horn.gif"))!;
        var image = store.ImagePathOf(clip)!;
        store.Remove(clip.Id);
        Assert.False(File.Exists(image));
    }

    [Fact]
    public void Pictures_that_are_not_pictures_or_too_large_are_refused()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.Add("Airhorn", Touch("a.wav"), 3000);
        Assert.Throws<InvalidOperationException>(() => store.SetImage(clip.Id, Picture("notes.txt")));
        var huge = Picture("huge.png");
        using (var stream = File.OpenWrite(huge)) { stream.SetLength(SoundboardStore.MaxImageBytes + 1); }
        Assert.Throws<InvalidOperationException>(() => store.SetImage(clip.Id, huge));
        Assert.Null(store.Clips[0].Image);
        Assert.Null(store.SetImage("missing", Picture("x.png")));
    }

    [Fact]
    public void A_missing_picture_or_one_outside_the_folder_is_dropped_but_the_sound_kept()
    {
        Touch("a.wav");
        Touch("b.wav");
        var outside = Picture("elsewhere.png");
        File.WriteAllText(Path.Combine(_folder, "soundboard.json"), $$"""
            {
              "sounds": [
                { "id": "1", "name": "Gone", "file": "a.wav", "durationMs": 1000, "image": "gone.png" },
                { "id": "2", "name": "Escape", "file": "b.wav", "durationMs": 1000, "image": {{System.Text.Json.JsonSerializer.Serialize(Path.Combine("..", Path.GetFileName(_outside), "elsewhere.png"))}} }
              ]
            }
            """);
        var store = SoundboardStore.Load(_folder);
        Assert.Equal(["Gone", "Escape"], store.Clips.Select(c => c.Name));
        Assert.All(store.Clips, clip => Assert.Null(clip.Image));
        store.Remove("2");
        Assert.True(File.Exists(outside));
    }

    [Theory]
    [InlineData(@"C:\clips\funny.MP4", true, true, false)]
    [InlineData("a.mkv", true, true, false)]
    [InlineData("a.webm", true, true, false)]
    [InlineData("a.mov", true, true, false)]
    [InlineData("a.mp3", true, false, false)]
    [InlineData("a.jpeg", false, false, true)]
    [InlineData("a.webp", false, false, true)]
    [InlineData("a.txt", false, false, false)]
    public void Files_are_told_apart_by_kind(string path, bool sound, bool video, bool image)
    {
        Assert.Equal(sound, SoundboardStore.IsSound(path));
        Assert.Equal(video, SoundboardStore.IsVideo(path));
        Assert.Equal(image, SoundboardStore.IsImage(path));
    }

    [Theory]
    [InlineData(null, SoundboardViewMode.Medium)]
    [InlineData("List", SoundboardViewMode.List)]
    [InlineData("small", SoundboardViewMode.Small)]
    [InlineData("Large", SoundboardViewMode.Large)]
    [InlineData("Huge", SoundboardViewMode.Medium)]
    [InlineData("2", SoundboardViewMode.Medium)]
    public void The_saved_view_is_read_back_or_falls_back_to_medium(string? saved, SoundboardViewMode mode) =>
        Assert.Equal(mode, SoundboardViews.Parse(saved));

    [Fact]
    public void The_view_is_kept_in_ui_json_and_an_old_one_has_the_default()
    {
        var path = Path.Combine(_outside, "ui.json");
        File.WriteAllText(path, """{ "Theme": "Dark" }""");
        Assert.Null(UiPreferences.Load(path, acrylicSupported: true).SoundboardView);

        (UiPreferences.Load(path, acrylicSupported: true) with { SoundboardView = SoundboardViews.Saved(SoundboardViewMode.List) }).Save(path);
        Assert.Equal(SoundboardViewMode.List, SoundboardViews.Parse(UiPreferences.Load(path, acrylicSupported: true).SoundboardView));

        File.WriteAllText(path, """{ "SoundboardView": "Gigantic" }""");
        Assert.Null(UiPreferences.Load(path, acrylicSupported: true).SoundboardView);
    }

    [Fact]
    public void Pad_size_steps_through_the_list_and_three_sizes()
    {
        Assert.Equal(SoundboardViewMode.Large, SoundboardViews.Step(SoundboardViewMode.Medium, 1));
        Assert.Equal(SoundboardViewMode.Large, SoundboardViews.Step(SoundboardViewMode.Large, 1));
        Assert.Equal(SoundboardViewMode.List, SoundboardViews.Step(SoundboardViewMode.Small, -1));
        Assert.Equal(SoundboardViewMode.List, SoundboardViews.Step(SoundboardViewMode.List, -1));
    }

    [Theory]
    [InlineData(SoundboardViewMode.Small, 860, 7)]
    [InlineData(SoundboardViewMode.Medium, 860, 5)]
    [InlineData(SoundboardViewMode.Large, 860, 3)]
    [InlineData(SoundboardViewMode.Large, 2500, 7)]
    [InlineData(SoundboardViewMode.Medium, 2500, 11)]
    [InlineData(SoundboardViewMode.Small, 2500, 17)]
    [InlineData(SoundboardViewMode.Small, 250, 2)]
    [InlineData(SoundboardViewMode.Large, 200, 1)]
    [InlineData(SoundboardViewMode.List, 400, 1)]
    [InlineData(SoundboardViewMode.List, 1300, 3)]
    [InlineData(SoundboardViewMode.List, 4000, 3)]
    public void Columns_fill_the_width(SoundboardViewMode mode, double width, int columns)
    {
        var grid = PadGrid.For(mode, width);
        Assert.Equal(columns, grid.Columns);
        var last = grid.Slot(columns - 1);
        Assert.Equal(width, last.X + last.Width, 6);
    }

    [Fact]
    public void Bigger_views_have_bigger_pads_at_the_same_width()
    {
        var small = PadGrid.For(SoundboardViewMode.Small, 1200);
        var medium = PadGrid.For(SoundboardViewMode.Medium, 1200);
        var large = PadGrid.For(SoundboardViewMode.Large, 1200);
        Assert.True(small.ItemWidth < medium.ItemWidth && medium.ItemWidth < large.ItemWidth);
        Assert.True(small.ItemHeight < medium.ItemHeight && medium.ItemHeight < large.ItemHeight);
        Assert.Equal(52, PadGrid.For(SoundboardViewMode.List, 1200).ItemHeight);
    }

    [Fact]
    public void Slots_run_row_by_row_and_the_height_covers_every_row()
    {
        var grid = new PadGrid(3, 100, 50, 10, 5);
        Assert.Equal(new PadSlot(220, 0, 100, 50), grid.Slot(2));
        Assert.Equal(new PadSlot(0, 55, 100, 50), grid.Slot(3));
        Assert.Equal(105, grid.Height(4));
        Assert.Equal(0, grid.Height(0));
    }

    [Theory]
    [InlineData(5, 5, 0)]
    [InlineData(250, 5, 2)]
    [InlineData(104, 5, 0)]
    [InlineData(116, 5, 1)]
    [InlineData(50, 70, 3)]
    [InlineData(999, 999, 4)]
    [InlineData(-50, -50, 0)]
    public void A_dragged_pad_lands_in_the_slot_under_it(double x, double y, int index) =>
        Assert.Equal(index, new PadGrid(3, 100, 50, 10, 5).IndexAt(x, y, 5));

    [Fact]
    public void While_dragging_the_others_close_up_behind_and_open_in_front()
    {
        // Dragging item 1 over 3: items 2 and 3 shift back one, the rest stay.
        Assert.Equal([0, 3, 1, 2, 4], Enumerable.Range(0, 5).Select(i => Reorder.Shown(i, 1, 3)));
        // Dragging item 3 over 0: items 0 to 2 shift forward one.
        Assert.Equal([1, 2, 3, 0, 4], Enumerable.Range(0, 5).Select(i => Reorder.Shown(i, 3, 0)));
        Assert.Equal([0, 1, 2], Enumerable.Range(0, 3).Select(i => Reorder.Shown(i, 1, 1)));
    }

    [Fact]
    public void Dropping_matches_what_the_drag_showed()
    {
        var store = new SoundboardStore(_folder);
        var ids = "ABCDE".Select(c => store.Add(c.ToString(), Touch(c + ".wav"), 1000).Id).ToArray();
        var shown = Enumerable.Range(0, 5).Select(i => Reorder.Shown(i, 1, 3)).ToArray();
        store.Move(ids[1], 3);
        for (var i = 0; i < 5; i++) { Assert.Equal(ids[i], store.Clips[shown[i]].Id); }
        Assert.Equal(["A", "C", "D", "B", "E"], SoundboardStore.Load(_folder).Clips.Select(c => c.Name));
    }

    [Theory]
    [InlineData(4, 10, 3, 1, 0, 5)]
    [InlineData(4, 10, 3, -1, 0, 3)]
    [InlineData(4, 10, 3, 0, 1, 7)]
    [InlineData(4, 10, 3, 0, -1, 1)]
    [InlineData(1, 10, 3, 0, -1, 0)]
    [InlineData(8, 10, 3, 0, 1, 9)]
    [InlineData(9, 10, 3, 1, 0, 9)]
    public void Keyboard_moves_step_by_one_or_a_row(int index, int count, int columns, int dx, int dy, int to) =>
        Assert.Equal(to, Reorder.Step(index, count, columns, dx, dy));

    [Fact]
    public void Pad_colors_persist_normalize_and_clear_cleanly()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.Add("Airhorn", Touch("a.wav"), 3000);
        Assert.Null(clip.Color);
        Assert.DoesNotContain("\"color\"", File.ReadAllText(Path.Combine(_folder, "soundboard.json")));

        var colored = store.SetColor(clip.Id, "blue")!;
        Assert.Equal("Blue", colored.Color);
        Assert.Equal("Blue", Assert.Single(SoundboardStore.Load(_folder).Clips).Color);

        var cleared = store.SetColor(clip.Id, null)!;
        Assert.Null(cleared.Color);
        Assert.Null(Assert.Single(SoundboardStore.Load(_folder).Clips).Color);
        Assert.DoesNotContain("\"color\"", File.ReadAllText(Path.Combine(_folder, "soundboard.json")));

        Assert.Null(store.SetColor("missing", "Red"));
    }

    [Fact]
    public void Imported_and_legacy_boards_preserve_valid_colors_and_ignore_unknown_ones()
    {
        Touch("a.wav");
        Touch("b.wav");
        Touch("c.wav");
        File.WriteAllText(Path.Combine(_folder, "soundboard.json"), """
            {
              "sounds": [
                { "id": "1", "name": "Legacy", "file": "a.wav", "durationMs": 1000 },
                { "id": "2", "name": "Lowercase", "file": "b.wav", "durationMs": 1000, "color": "teal" },
                { "id": "3", "name": "Invalid", "file": "c.wav", "durationMs": 1000, "color": "chartreuse" }
              ],
              "volume": 1
            }
            """);

        var store = SoundboardStore.Load(_folder);
        Assert.Equal([null, "Teal", null], store.Clips.Select(c => c.Color));
        // Newly added media starts uncolored and leaves existing pad colors intact.
        var added = store.Add("Fresh", Touch("d.wav"), 1500);
        Assert.Null(added.Color);
        var reloaded = SoundboardStore.Load(_folder);
        Assert.Equal([null, "Teal", null, null], reloaded.Clips.Select(c => c.Color));
    }

    [Fact]
    public void Color_pictures_trims_and_ids_survive_edits_and_moves()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.Add("Airhorn", Touch("a.wav"), 3000);
        clip = store.SetImage(clip.Id, Picture("horn.png"))!;
        clip = store.SetColor(clip.Id, "Purple")!;
        store.Update(clip with { Name = "Big Horn", StartMs = 150, EndMs = 2400, Volume = 0.75 });
        clip = store.SetImage(clip.Id, Picture("horn2.webp"))!;
        Assert.Equal("Purple", clip.Color);
        Assert.EndsWith(".webp", clip.Image);

        clip = store.RemoveImage(clip.Id)!;
        Assert.Equal("Purple", clip.Color);
        Assert.Null(clip.Image);

        var loaded = Assert.Single(SoundboardStore.Load(_folder).Clips);
        Assert.Equal(clip.Id, loaded.Id);
        Assert.Equal("Big Horn", loaded.Name);
        Assert.Equal("Purple", loaded.Color);
        Assert.Equal(150, loaded.StartMs);
        Assert.Equal(2400, loaded.EndMs);
        Assert.Equal(0.75, loaded.Volume);
    }

    [Fact]
    public void Sorting_by_color_groups_palette_order_preserves_inner_order_and_puts_uncolored_last()
    {
        var store = new SoundboardStore(_folder);
        var u1 = store.Add("Plain 1", Touch("u1.wav"), 1000);
        var b1 = store.SetColor(store.Add("Blue 1", Touch("b1.wav"), 1000).Id, "Blue")!;
        var r1 = store.SetColor(store.Add("Red 1", Touch("r1.wav"), 1000).Id, "Red")!;
        var u2 = store.Add("Plain 2", Touch("u2.wav"), 1000);
        var b2 = store.SetColor(store.Add("Blue 2", Touch("b2.wav"), 1000).Id, "Blue")!;
        var r2 = store.SetColor(store.Add("Red 2", Touch("r2.wav"), 1000).Id, "Red")!;
        var p1 = store.SetColor(store.Add("Pink 1", Touch("p1.wav"), 1000).Id, "Pink")!;

        Assert.True(store.SortByColor());
        Assert.Equal([r1.Id, r2.Id, b1.Id, b2.Id, p1.Id, u1.Id, u2.Id], store.Clips.Select(c => c.Id));
        Assert.Equal(["Red 1", "Red 2", "Blue 1", "Blue 2", "Pink 1", "Plain 1", "Plain 2"],
            SoundboardStore.Load(_folder).Clips.Select(c => c.Name));
        // Already grouped: second sort is a no-op.
        Assert.False(store.SortByColor());
    }

    [Fact]
    public void Every_palette_color_meets_accessible_contrast_for_text_accent_and_swatches()
    {
        static double Luminance(int rgb)
        {
            static double Channel(int value)
            {
                var c = value / 255.0;
                return c <= 0.03928 ? c / 12.92 : Math.Pow((c + 0.055) / 1.055, 2.4);
            }
            return 0.2126 * Channel((rgb >> 16) & 0xFF) + 0.7152 * Channel((rgb >> 8) & 0xFF) + 0.0722 * Channel(rgb & 0xFF);
        }

        static double Contrast(int a, int b)
        {
            var la = Luminance(a);
            var lb = Luminance(b);
            return (Math.Max(la, lb) + 0.05) / (Math.Min(la, lb) + 0.05);
        }

        Assert.Equal(8, PadColor.Palette.Count);
        Assert.Equal(PadColor.Palette.Count, PadColor.Palette.Select(c => c.Name).Distinct(StringComparer.OrdinalIgnoreCase).Count());
        foreach (var color in PadColor.Palette)
        {
            Assert.True(Contrast(0xFFFFFF, color.Fill) >= 4.5, $"{color.Name} fill contrast with white is too low.");
            Assert.True(Contrast(0xA6FF00, color.Fill) >= 3.0, $"{color.Name} fill contrast with lime accent is too low.");
            Assert.True(Contrast(0xF9F9F9, color.Fill) >= 4.5, $"{color.Name} light-theme swatch contrast is too low.");
            Assert.True(Contrast(0x2C2C2C, color.Swatch) >= 3.0, $"{color.Name} dark-theme swatch contrast is too low.");
        }
    }

    [Theory]
    [InlineData(SoundboardViewMode.Small, 420, 96)]
    [InlineData(SoundboardViewMode.Small, 1400, 96)]
    [InlineData(SoundboardViewMode.Medium, 420, 112)]
    [InlineData(SoundboardViewMode.Medium, 1400, 112)]
    [InlineData(SoundboardViewMode.Large, 420, 150)]
    [InlineData(SoundboardViewMode.Large, 1400, 150)]
    public void Grid_pads_leave_room_for_three_title_lines_and_footer(SoundboardViewMode mode, double width, double minHeight)
    {
        var grid = PadGrid.For(mode, width);
        Assert.True(grid.ItemHeight >= minHeight, $"{mode} at {width}px was {grid.ItemHeight}px tall (expected >= {minHeight}px).");
    }
}
