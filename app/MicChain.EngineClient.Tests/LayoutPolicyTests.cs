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
    public void Effective_viewports_select_the_intended_layout(double width,double height,int scale,bool tabs,bool expanded)
    {
        var policy=LayoutPolicy.FromViewport(width,height,scale);
        Assert.Equal(tabs,policy.Tabs);
        Assert.Equal(expanded,policy.ExpandedEditor);
        Assert.Equal(width/policy.Scale,policy.Width);
    }
    // Client widths of the 900, 1180, 1600 and 2200 px windows the UI is checked at.
    [Theory]
    [InlineData(884,744,false,false,false)]
    [InlineData(1004,744,false,false,false)]
    [InlineData(1164,744,true,false,false)]
    [InlineData(1584,924,true,false,false)]
    [InlineData(2184,1084,true,false,false)]
    [InlineData(800,700,false,false,false)]
    [InlineData(640,700,false,true,true)]
    [InlineData(404,584,false,true,true)]
    public void Narrow_windows_use_tabs_and_wrap_the_footer(double width,double height,bool metadata,bool tabs,bool wrapFooter)
    {
        var policy=LayoutPolicy.FromViewport(width,height,0);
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
    public void Ui_preference_roundtrip_preserves_theme_background_and_scale()
    {
        var value=new UiPreferences {Scale=150,Theme="System",Editor="Pop out",Background="Acrylic",Tint="#4A78D0",TintStrength=37};
        var json=System.Text.Json.JsonSerializer.Serialize(value,UiJsonContext.Default.UiPreferences);
        Assert.Equal(value,System.Text.Json.JsonSerializer.Deserialize(json,UiJsonContext.Default.UiPreferences));
    }
    [Theory]
    [InlineData(true,"Acrylic")]
    [InlineData(false,"Solid")]
    public void Ui_preferences_move_the_removed_gradient_background_and_ignore_density(bool acrylic,string expected)
    {
        // What 1.0.0-alpha.4 could save: a Gradient background and an effect list density.
        var saved=System.Text.Json.JsonSerializer.Deserialize("""{"Background":"Gradient","Density":"Comfortable","Theme":"Dark"}""",UiJsonContext.Default.UiPreferences)!;
        var value=UiPreferences.Normalize(saved,acrylic);
        Assert.Equal(expected,value.Background);
        Assert.Equal("Dark",value.Theme);
        Assert.Equal("Mica Alt",UiPreferences.Normalize(saved with {Background="Mica Alt"},acrylic).Background);
    }
    [Fact]
    public void Ui_preferences_from_an_older_version_keep_the_defaults_of_missing_settings()
    {
        // What 1.0.0-alpha.1 saved: no AutoUpdate, and a file may lack any key.
        var value=System.Text.Json.JsonSerializer.Deserialize("""{"Theme":"Light","Width":1000,"Height":700}""",UiJsonContext.Default.UiPreferences)!;
        Assert.True(value.AutoUpdate);
        Assert.Equal(20,value.TintStrength);
        Assert.Equal("Light",value.Theme);
        Assert.Equal(340,value.ChainWidth);
    }
    [Theory]
    // Room to the right and below: it only grows.
    [InlineData(100,100,1180,760, 469,0, 100,100,1649,760)]
    // Near the corner: it moves just far enough to stay on screen.
    [InlineData(700,300,1180,760, 469,0, 271,280,1649,760)]
    // More than the screen has: it fills the screen's width.
    [InlineData(100,100,1180,760, 2000,0, 0,100,1920,760)]
    // Against the left edge, with its invisible border outside: same.
    [InlineData(-8,0,1180,760, 469,0, -8,0,1649,760)]
    // Mostly on another screen (or a hidden test window): it stays put.
    [InlineData(-5000,-5000,1180,760, 200,100, -5000,-5000,1380,860)]
    [InlineData(1500,100,1180,760, 200,100, 1500,100,1380,860)]
    // Never smaller, even when it is already larger than the screen.
    [InlineData(0,0,2200,1200, 50,50, 0,0,2200,1200)]
    [InlineData(100,100,1180,760, -300,-300, 100,100,1180,760)]
    public void Making_room_grows_the_window_without_leaving_its_screen(int x,int y,int width,int height,int more,int moreHeight,int newX,int newY,int newWidth,int newHeight)
    {
        var grown=LayoutPolicy.Grow(new(x,y,width,height),more,moreHeight,new(0,0,1920,1040));
        Assert.Equal(new LayoutPolicy.Bounds(newX,newY,newWidth,newHeight),grown);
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
