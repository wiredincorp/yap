using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class EffectResponseTests
{
    [Theory]
    [InlineData(8000)]
    [InlineData(48000)]
    [InlineData(192000)]
    public void Eq_center_matches_gain_and_highpass_matches_cutoff_at_real_sample_rates(double rate)
    {
        var eq=new EffectConfig {Kind=EffectKind.Equalizer,FrequencyHz=1000,Q=0.707f,GainDb=6};
        Assert.Equal(6,EffectResponse.FrequencyDb(eq,1000,rate),6);
        var highpass=eq with{Kind=EffectKind.HighPass};
        Assert.InRange(EffectResponse.FrequencyDb(highpass,1000,rate),-3.02,-3);
        Assert.True(EffectResponse.FrequencyDb(highpass,20,rate)<-60);
    }
    [Fact]
    public void Preview_honors_nyquist_guard_and_bypass()
    {
        var effect=new EffectConfig {Kind=EffectKind.Equalizer,FrequencyHz=20000,GainDb=-12};
        Assert.Equal(-12,EffectResponse.FrequencyDb(effect,3600,8000),6);
        Assert.Equal(0,EffectResponse.FrequencyDb(effect with{Enabled=false},1000,48000));
        Assert.Equal(-20,EffectResponse.SteadyOutputDb(effect with{Enabled=false},-20));
    }
    [Fact]
    public void Multi_band_eq_preview_adds_bands_and_treats_null_as_the_legacy_bell()
    {
        var legacy=new EffectConfig {Kind=EffectKind.Equalizer,FrequencyHz=1000,Q=0.707f,GainDb=6};
        Assert.Equal(6,EffectResponse.FrequencyDb(legacy,1000,48000),6);
        Assert.Equal(0,EffectResponse.FrequencyDb(legacy with{Bands=[]},1000,48000));
        var eq=legacy with{Bands=
        [
            new EqBand {Shape=EqShape.Bell,FrequencyHz=1000,GainDb=9,Q=4},
            new EqBand {Shape=EqShape.Bell,FrequencyHz=4000,GainDb=-6,Q=4},
            new EqBand {Shape=EqShape.LowCut,FrequencyHz=80,Q=0.707f},
            new EqBand {Shape=EqShape.HighShelf,FrequencyHz=8000,GainDb=12,Q=0.707f,Enabled=false},
        ]};
        Assert.Equal(9,EffectResponse.FrequencyDb(eq,1000,48000),1);
        Assert.Equal(-6,EffectResponse.FrequencyDb(eq,4000,48000),1);
        Assert.InRange(EffectResponse.FrequencyDb(eq,80,48000),-3.1,-2.9);
        Assert.InRange(EffectResponse.FrequencyDb(eq,18000,48000),-0.5,0.5);
        Assert.InRange(EffectResponse.BandDb(EqShape.LowShelf,100,6,0.707,20,48000),5.5,6.01);
        Assert.True(EffectResponse.BandDb(EqShape.Notch,2000,0,8,2000,48000)<-60);
        Assert.InRange(EffectResponse.BandDb(EqShape.HighCut,5000,0,0.707,5000,48000),-3.1,-2.9);
    }
    [Fact]
    public void Eq_bands_round_trip_through_the_engine_json_and_compare_by_value()
    {
        var chain=new ChainConfig(false,[new EffectConfig {Kind=EffectKind.Equalizer,Bands=[new EqBand {Shape=EqShape.LowShelf,FrequencyHz=120,GainDb=3}]}]);
        var json=System.Text.Json.JsonSerializer.Serialize(chain,EngineJsonContext.Default.ChainConfig);
        Assert.Contains("\"shape\":\"lowShelf\"",json);
        var back=System.Text.Json.JsonSerializer.Deserialize(json,EngineJsonContext.Default.ChainConfig)!;
        Assert.Equal(chain.Effects[0],back.Effects[0]);
        Assert.NotEqual(chain.Effects[0],back.Effects[0] with{Bands=[]});
        Assert.Equal(chain.Effects[0].GetHashCode(),back.Effects[0].GetHashCode());
        var legacy=System.Text.Json.JsonSerializer.Serialize(new ChainConfig(false,[new EffectConfig()]),EngineJsonContext.Default.ChainConfig);
        Assert.DoesNotContain("bands",legacy);
    }
    [Fact]
    public void Dynamics_curves_represent_the_actual_steady_state_rules()
    {
        var compressor=new EffectConfig {Kind=EffectKind.Compressor,ThresholdDb=-20,Ratio=4,GainDb=2};
        Assert.Equal(-15.5,EffectResponse.SteadyOutputDb(compressor,-10));
        Assert.Equal(-28,EffectResponse.SteadyOutputDb(compressor,-30));
        Assert.Equal(-1,EffectResponse.SteadyOutputDb(new(){Kind=EffectKind.Limiter},0));
        Assert.Equal(-100,EffectResponse.SteadyOutputDb(new(){Kind=EffectKind.Gate},-50));
        Assert.Equal(-40,EffectResponse.SteadyOutputDb(new(){Kind=EffectKind.Gate},-40));
    }
    [Theory]
    [InlineData(20,20000,1000,true)]
    [InlineData(0.1,200,10,true)]
    [InlineData(-60,24,-8,false)]
    public void Slider_mapping_roundtrips_meaningful_audio_values(double min,double max,double value,bool logarithmic)
    {
        var position=EffectResponse.ToSlider(value,min,max,logarithmic);
        Assert.InRange(position,0,1);
        Assert.Equal(value,EffectResponse.FromSlider(position,min,max,logarithmic),8);
        Assert.Equal(min,EffectResponse.FromSlider(-1,min,max,logarithmic),8);
        Assert.Equal(max,EffectResponse.FromSlider(2,min,max,logarithmic),8);
    }
}
