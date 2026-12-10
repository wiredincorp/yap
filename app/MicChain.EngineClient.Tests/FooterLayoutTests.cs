using System.Text.Json;
using MicChain.App;
using Xunit;
namespace MicChain.EngineClient.Tests;

public sealed class FooterLayoutTests
{
    [Fact]
    public void A_missing_order_is_the_default()
    {
        Assert.Equal(FooterLayout.Default, FooterLayout.Order(null));
        Assert.Empty(FooterLayout.Hidden(null));
        Assert.True(FooterLayout.IsDefault(null, null));
    }

    [Fact]
    public void Unknown_and_repeated_parts_are_dropped_and_missing_ones_return_to_their_place()
    {
        // A newer version's part, a repeat, and no "presets" (added in a later version, say).
        var order = FooterLayout.Order(["transport", "mixer-v9", "meters", "input", "output", "status", "transport"]);
        Assert.Equal(["transport", "meters", "input", "output", "presets", "status"], order);
        Assert.Equal(["meters"], FooterLayout.Hidden(["meters", "nope", "meters"]));
    }

    [Fact]
    public void Everything_hidden_is_not_kept_and_the_last_part_cannot_be_hidden()
    {
        Assert.Empty(FooterLayout.Hidden(FooterLayout.Default));
        IReadOnlyList<string> hidden = FooterLayout.Default.Where(id => id != "transport").ToList();
        Assert.True(FooterLayout.IsLastShown(hidden, "transport"));
        Assert.Equal(hidden, FooterLayout.SetShown(hidden, "transport", shown: false));
        Assert.DoesNotContain("meters", FooterLayout.SetShown(hidden, "meters", shown: true));
    }

    [Fact]
    public void Moving_a_part_keeps_every_part_once()
    {
        var moved = FooterLayout.Move(FooterLayout.Default, "transport", 0);
        Assert.Equal("transport", moved[0]);
        Assert.Equal(FooterLayout.Default.Count, moved.Distinct().Count());
        Assert.Same(FooterLayout.Default, FooterLayout.Move(FooterLayout.Default, "unknown", 0));
        Assert.Null(FooterLayout.Saved(FooterLayout.Default));
        Assert.Null(FooterLayout.SavedHidden([]));
    }

    [Fact]
    public void Each_layout_shows_only_its_own_parts()
    {
        Assert.Equal(["meters", "input", "output", "status", "transport"], FooterLayout.Visible(null, null, tabs: false));
        Assert.Equal(["meters", "presets", "transport"], FooterLayout.Visible(null, null, tabs: true));
        Assert.Equal(["transport", "presets"], FooterLayout.Visible(["transport", "meters", "input", "output", "status", "presets"], ["meters"], tabs: true));
    }

    [Fact]
    public void Preferences_without_footer_fields_load_with_the_default()
    {
        var value = JsonSerializer.Deserialize("{\"Theme\":\"Light\"}", UiJsonContext.Default.UiPreferences)!;
        Assert.Null(value.FooterOrder);
        Assert.Null(value.FooterHidden);
        var saved = JsonSerializer.Serialize(new UiPreferences { FooterOrder = ["transport"], FooterHidden = ["status"] }, UiJsonContext.Default.UiPreferences);
        var loaded = JsonSerializer.Deserialize(saved, UiJsonContext.Default.UiPreferences)!;
        Assert.Equal(["transport"], loaded.FooterOrder!);
        Assert.Equal(["status"], loaded.FooterHidden!);
    }
}
