using MicChain.App;
using Xunit;
namespace MicChain.EngineClient.Tests;

public sealed class LayoutPolicyTests
{
    [Theory]
    [InlineData(360,640,0,true,false)]
    [InlineData(960,540,0,false,false)]
    [InlineData(1600,900,0,false,true)]
    [InlineData(3840,2160,0,false,true)]
    [InlineData(1920,1080,150,false,true)]
    [InlineData(640,480,125,true,false)]
    [InlineData(480,640,150,true,false)]
    public void Effective_viewports_select_the_intended_layout(double width,double height,int scale,bool stacked,bool expanded)
    {
        var policy=LayoutPolicy.FromViewport(width,height,scale);
        Assert.Equal(stacked,policy.StackRouting);
        Assert.Equal(expanded,policy.ExpandedEditor);
        Assert.Equal(width/policy.Scale,policy.Width);
    }
    // Client widths of the 900, 1180, 1600 and 2200 px windows the UI is checked at.
    [Theory]
    [InlineData(884,744,false,false,false,false)]
    [InlineData(1004,744,true,false,false,false)]
    [InlineData(1164,744,true,true,false,false)]
    [InlineData(1584,924,true,true,false,false)]
    [InlineData(2184,1084,true,true,false,false)]
    [InlineData(800,700,false,false,false,false)]
    [InlineData(640,700,false,false,true,true)]
    [InlineData(404,584,false,false,true,true)]
    public void Title_bar_holds_routing_from_a_1000_px_window_and_narrow_windows_use_tabs(double width,double height,bool inlineRouting,bool metadata,bool tabs,bool wrapFooter)
    {
        var policy=LayoutPolicy.FromViewport(width,height,0);
        Assert.Equal(inlineRouting,policy.InlineRouting);
        Assert.Equal(metadata,policy.ShowMetadata);
        Assert.Equal(tabs,policy.Tabs);
        Assert.Equal(wrapFooter,policy.WrapFooter);
        Assert.Equal(wrapFooter,policy.CompactTransport);
    }
    [Fact]
    public void Short_windows_preserve_transport_space_by_hiding_metadata()
    {
        var policy=LayoutPolicy.FromViewport(1280,400,0);
        Assert.False(policy.ShowCounters);Assert.False(policy.ShowMetadata);
    }
    [Fact]
    public void Ui_preference_roundtrip_preserves_density_theme_and_scale()
    {
        var value=new UiPreferences {Scale=150,Density="Comfortable",Theme="System",Editor="Pop out",Background="Acrylic",Tint="#4A78D0",TintStrength=37};
        var json=System.Text.Json.JsonSerializer.Serialize(value,UiJsonContext.Default.UiPreferences);
        Assert.Equal(value,System.Text.Json.JsonSerializer.Deserialize(json,UiJsonContext.Default.UiPreferences));
    }
    [Theory]
    [InlineData("#a6ff00","#A6FF00")]
    [InlineData("  4a78d0  ","#4A78D0")]
    public void Custom_tint_normalizes_without_losing_rgb(string input,string expected)
    {
        Assert.True(UiPreferences.TryNormalizeTint(input,out var actual));
        Assert.Equal(expected,actual);
    }
    [Theory]
    [InlineData("#GG0000")]
    [InlineData("#F00")]
    [InlineData("#FFA6FF00")]
    [InlineData(null)]
    public void Invalid_or_alpha_tint_does_not_reach_the_material(string? input)
    {
        Assert.False(UiPreferences.TryNormalizeTint(input,out _));
    }
}
