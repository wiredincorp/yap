using System.Text.Json;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class ChainDragPolicyTests
{
    [Fact]
    public void Target_uses_hysteresis_around_original_midpoints()
    {
        double[] centers = [30, 90, 150, 210];

        // Midpoint between 0 and 1 is 60; dead band is 56..64.
        Assert.Equal(0, ChainDragPolicy.Target(centers, 0, 60));
        Assert.Equal(0, ChainDragPolicy.Target(centers, 0, 64));
        Assert.Equal(1, ChainDragPolicy.Target(centers, 0, 64.5));

        // Reversing inside the dead band keeps slot 1 open.
        Assert.Equal(1, ChainDragPolicy.Target(centers, 1, 60));
        Assert.Equal(1, ChainDragPolicy.Target(centers, 1, 56));
        Assert.Equal(0, ChainDragPolicy.Target(centers, 1, 55.5));

        // Fast jump crosses multiple slots in one step.
        Assert.Equal(3, ChainDragPolicy.Target(centers, 0, 200));
        Assert.Equal(0, ChainDragPolicy.Target(centers, 3, 10));
    }

    [Fact]
    public void Target_handles_empty_and_single_row_lists()
    {
        Assert.Equal(0, ChainDragPolicy.Target([], 0, 50));
        Assert.Equal(0, ChainDragPolicy.Target([30], 0, 100));
        Assert.Equal(0, ChainDragPolicy.Target([30], 5, -10));
    }

    [Fact]
    public void SiblingOffset_and_TargetSlotTop_stay_exact_for_variable_row_heights()
    {
        // Row 0: [2, 42] (h=40, span=44)
        // Row 1: [46, 106] (h=60, span=64)
        // Row 2: [110, 160] (h=50, span=54)
        double[] tops = [2, 46, 110];
        double[] heights = [40, 60, 50];

        // Drag row 0 (span 44) to slot 2: rows 1 and 2 shift up by 44, gap starts at 120.
        Assert.Equal(0, ChainDragPolicy.SiblingOffset(0, 0, 2, 44));
        Assert.Equal(-44, ChainDragPolicy.SiblingOffset(1, 0, 2, 44));
        Assert.Equal(-44, ChainDragPolicy.SiblingOffset(2, 0, 2, 44));
        Assert.Equal(120, ChainDragPolicy.TargetSlotTop(tops, heights, 0, 2));

        // Drag row 2 (span 54) to slot 0: rows 0 and 1 shift down by 54, gap starts at 2.
        Assert.Equal(54, ChainDragPolicy.SiblingOffset(0, 2, 0, 54));
        Assert.Equal(54, ChainDragPolicy.SiblingOffset(1, 2, 0, 54));
        Assert.Equal(0, ChainDragPolicy.SiblingOffset(2, 2, 0, 54));
        Assert.Equal(2, ChainDragPolicy.TargetSlotTop(tops, heights, 2, 0));

        // Drag row 2 to slot 1: only row 1 shifts, gap starts at 46.
        Assert.Equal(0, ChainDragPolicy.SiblingOffset(0, 2, 1, 54));
        Assert.Equal(54, ChainDragPolicy.SiblingOffset(1, 2, 1, 54));
        Assert.Equal(46, ChainDragPolicy.TargetSlotTop(tops, heights, 2, 1));
    }

    [Fact]
    public void Remove_requires_press_hold_and_uses_hysteresis()
    {
        const double width = 340; // threshold = 95.2

        // Quick drag without initial hold never arms removal, even far sideways.
        Assert.False(ChainDragPolicy.Remove(held: false, armed: false, dx: 200, dy: 0, width));

        // Held row must pass sideways threshold and dominate vertical motion.
        Assert.False(ChainDragPolicy.Remove(held: true, armed: false, dx: 90, dy: 0, width));
        Assert.False(ChainDragPolicy.Remove(held: true, armed: false, dx: 100, dy: 95, width));
        Assert.True(ChainDragPolicy.Remove(held: true, armed: false, dx: 96, dy: 10, width));
        Assert.True(ChainDragPolicy.Remove(held: true, armed: false, dx: -96, dy: 10, width));

        // Hysteresis keeps removal armed for small inward jitter, then cleanly disarms.
        Assert.True(ChainDragPolicy.Remove(held: true, armed: true, dx: 86, dy: 10, width));
        Assert.False(ChainDragPolicy.Remove(held: true, armed: true, dx: 70, dy: 10, width));

        // Pulling far off the sidebar still arms removal even after earlier vertical travel.
        Assert.True(ChainDragPolicy.Remove(held: true, armed: false, dx: 150, dy: 180, width));
    }

    [Fact]
    public void Confirm_effect_removal_defaults_true_and_roundtrips_in_preferences()
    {
        Assert.True(new UiPreferences().ConfirmEffectRemoval);

        // Older ui.json without ConfirmEffectRemoval defaults to true.
        var legacy = JsonSerializer.Deserialize("""{"Theme":"Dark","Width":1180}""", UiJsonContext.Default.UiPreferences)!;
        Assert.True(legacy.ConfirmEffectRemoval);
        Assert.True(UiPreferences.Normalize(legacy, acrylicSupported: true).ConfirmEffectRemoval);

        // Explicit false persists across JSON roundtrip and Normalize.
        var disabled = new UiPreferences { ConfirmEffectRemoval = false };
        var json = JsonSerializer.Serialize(disabled, UiJsonContext.Default.UiPreferences);
        var loaded = JsonSerializer.Deserialize(json, UiJsonContext.Default.UiPreferences)!;
        Assert.False(loaded.ConfirmEffectRemoval);
        Assert.False(UiPreferences.Normalize(loaded, acrylicSupported: true).ConfirmEffectRemoval);
    }
}
