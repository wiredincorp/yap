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
        // A newer version's part, a repeat, and no "headphones" or "presets" (added in a later version, say).
        var order = FooterLayout.Order(["transport", "mixer-v9", "meters", "input", "status", "transport"]);
        Assert.Equal(["transport", "meters", "input", "headphones", "presets", "status", "latency"], order);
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
    public void Headphone_EQ_comes_and_goes_so_it_never_counts_as_the_last_part_shown()
    {
        // Headphone EQ alone is not enough: on most pages it is not there.
        IReadOnlyList<string> allButHeadphones = FooterLayout.Default.Where(id => id != "headphones").ToList();
        Assert.Empty(FooterLayout.Hidden(allButHeadphones));
        IReadOnlyList<string> hidden = FooterLayout.Default.Where(id => id is not ("transport" or "headphones")).ToList();
        Assert.Equal(hidden, FooterLayout.SetShown(hidden, "transport", shown: false));
        Assert.False(FooterLayout.IsLastShown(hidden, "headphones"));
        Assert.Contains("headphones", FooterLayout.SetShown(hidden, "headphones", shown: false));
    }

    [Fact]
    public void A_saved_output_picker_hands_its_place_to_the_output_button()
    {
        // Saved before the output picker joined the headphones/status button.
        Assert.Equal(["transport", "status", "latency", "meters", "headphones", "presets", "input"],
            FooterLayout.Order(["transport", "output", "meters", "input", "status"]));
        Assert.Equal(["meters"], FooterLayout.Hidden(["output", "meters"]));
        // The old default order, with the output picker hidden, is today's default.
        Assert.True(FooterLayout.IsDefault(["meters", "input", "output", "status", "presets", "transport"], ["output"]));
    }

    [Fact]
    public void A_footer_arranged_before_the_latency_readout_keeps_its_order_and_drops_legacy_virtualmic()
    {
        // Saved before virtual mic folded into the input dropdown and latency got its own slot.
        Assert.Equal(["transport", "meters", "input", "status", "latency", "headphones", "presets"],
            FooterLayout.Order(["transport", "meters", "input", "virtualmic", "status", "headphones", "presets"]));
        Assert.Equal(["status", "latency", "meters", "input", "headphones", "presets", "transport"],
            FooterLayout.Order(["status", "latency", "meters", "input", "headphones", "presets", "transport"]));
        // The old default order is today's default, so nothing is saved for it.
        Assert.True(FooterLayout.IsDefault(["meters", "input", "virtualmic", "status", "headphones", "presets", "transport"], ["virtualmic"]));
        Assert.Equal(["meters", "input", "status", "transport"], FooterLayout.Visible(null, ["latency"], tabs: false));
        // Like the microphone and headphones pills, latency lives in the Routing view of narrow windows.
        Assert.False(FooterLayout.AppliesTo("latency", tabs: true));
        Assert.Equal("Wide windows", FooterLayout.Where("latency"));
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
        Assert.Equal(["meters", "input", "status", "latency", "transport"], FooterLayout.Visible(null, null, tabs: false));
        Assert.Equal(["meters", "presets", "transport"], FooterLayout.Visible(null, null, tabs: true));
        Assert.Equal(["transport", "presets"], FooterLayout.Visible(["transport", "meters", "input", "status", "presets"], ["meters"], tabs: true));
    }

    [Fact]
    public void Headphone_EQ_shows_only_when_it_applies_and_takes_the_presets_place_in_narrow_windows()
    {
        Assert.Equal(["meters", "input", "status", "latency", "headphones", "transport"], FooterLayout.Visible(null, null, tabs: false, headphones: true));
        Assert.Equal(["meters", "headphones", "transport"], FooterLayout.Visible(null, null, tabs: true, headphones: true));
        // Hidden by the user: it stays hidden, and the presets still give way on its page.
        Assert.Equal(["meters", "transport"], FooterLayout.Visible(null, ["headphones"], tabs: true, headphones: true));
        Assert.Equal(["meters", "input", "status", "latency", "transport"], FooterLayout.Visible(null, ["headphones"], tabs: false, headphones: true));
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
