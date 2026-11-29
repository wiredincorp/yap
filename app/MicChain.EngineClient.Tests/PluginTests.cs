using System.Text.Json;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>Plugin catalog parsing and live VST3 hosting through the real engine.</summary>
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class PluginTests
{
    private const string FixtureClass = "5222336E2254004AAA69301AF318797D";

    [Fact]
    public void The_catalog_keeps_effects_and_leaves_out_instruments()
    {
        using var report = JsonDocument.Parse("""
            {"path":"C:/p/Serum2.vst3","vendor":"Xfer Records","classes":[
              {"id":"A1","name":"Serum 2","category":"Audio Module Class","subCategories":"Instrument|Synth","vendor":""},
              {"id":"A2","name":"Serum 2","category":"Component Controller Class","subCategories":"","vendor":""},
              {"id":"A3","name":"Serum 2 FX","category":"Audio Module Class","subCategories":"Fx","vendor":""},
              {"id":"A4","name":"Old","category":"Audio Module Class"}]}
            """);

        var effects = PluginCatalog.Effects("C:/p/Serum2.vst3", report.RootElement).ToList();

        Assert.Equal(["Serum 2 FX", "Old"], effects.Select(e => e.Name));
        Assert.All(effects, e => Assert.Equal("Xfer Records", e.Vendor));
        Assert.True(PluginCatalog.IsInstrument("Instrument|Synth"));
        Assert.False(PluginCatalog.IsInstrument("Fx|Instrument"));
        Assert.False(PluginCatalog.IsInstrument(""));
    }

    [Fact]
    public void Each_added_plugin_is_its_own_instance()
    {
        var entry = new PluginCatalogEntry("C:/p/a.vst3", FixtureClass, "Gain", "Vendor", "Fx");
        Assert.NotEqual(entry.ToPluginRef().Id, entry.ToPluginRef().Id);
    }

    [Fact]
    public void A_quarantined_plugin_status_is_read_and_older_engines_default_to_not_quarantined()
    {
        var crashed = JsonSerializer.Deserialize("""
            {"id":"p1","loaded":false,"error":"Turned off after it crashed","latencySamples":0,"quarantined":true}
            """, EngineJsonContext.Default.PluginStatus)!;
        Assert.True(crashed.Quarantined);
        Assert.False(crashed.Loaded);
        var older = JsonSerializer.Deserialize("""
            {"id":"p2","loaded":true,"error":null,"latencySamples":64}
            """, EngineJsonContext.Default.PluginStatus)!;
        Assert.False(older.Quarantined);
    }

    [Fact]
    public async Task The_engine_advertises_quarantine_and_accepts_a_per_plugin_retry()
    {
        await using var engine = await EngineLauncher.ConnectOrStartAsync(new EngineLaunchOptions
        {
            PipeName = $"MicChain.Engine.test.{Environment.ProcessId}.{Guid.NewGuid():N}",
            Ephemeral = true,
            ExitWhenIdle = true,
        });
        Assert.Contains("plugins.quarantine.v1", engine.Info.Capabilities!);
        // Nothing is quarantined: the retry changes nothing and returns the state.
        var state = await engine.RetryPluginAsync("not-in-the-chain");
        Assert.Null(state.PluginsSuspended);
        Assert.All(state.Plugins ?? [], status => Assert.False(status.Quarantined));
    }

    /// <summary>Needs the locally built gain fixture (YAP_VST3_FIXTURE); skipped without it.</summary>
    [Fact]
    public async Task A_plugin_effect_loads_after_its_safety_check_and_takes_parameter_edits()
    {
        if (Environment.GetEnvironmentVariable("YAP_VST3_FIXTURE") is not { } fixture) { return; }
        await using var engine = await EngineLauncher.ConnectOrStartAsync(new EngineLaunchOptions
        {
            PipeName = $"MicChain.Engine.test.{Environment.ProcessId}.{Guid.NewGuid():N}",
            Ephemeral = true,
            ExitWhenIdle = true,
        });
        var plugin = new PluginCatalogEntry(fixture, FixtureClass, "Gain", "Vendor", "Fx").ToPluginRef();

        var state = await engine.SetChainAsync(new ChainConfig(false,
            [new EffectConfig { Kind = EffectKind.Gain }, new EffectConfig { Kind = EffectKind.Plugin, Plugin = plugin }]));

        var status = Assert.Single(state.Plugins!);
        Assert.Equal(plugin.Id, status.Id);
        Assert.True(status.Loaded, status.Error);
        Assert.Equal(plugin, state.Settings.Chain!.Effects[1].Plugin);

        var parameters = await engine.GetPluginParametersAsync(plugin.Id);
        Assert.NotEmpty(parameters);
        var text = await engine.SetPluginParameterAsync(plugin.Id, parameters[0].Id, 0.5);
        Assert.False(string.IsNullOrEmpty(text));
        Assert.Equal(0.5, (await engine.GetPluginParametersAsync(plugin.Id))[0].Value, 6);

        // A plugin that is not a VST3 module fails its check and is reported, not loaded.
        var broken = plugin with { Id = Guid.NewGuid().ToString("N"), Path = typeof(PluginTests).Assembly.Location };
        state = await engine.SetChainAsync(new ChainConfig(false,
            [new EffectConfig { Kind = EffectKind.Plugin, Plugin = plugin }, new EffectConfig { Kind = EffectKind.Plugin, Plugin = broken }]));
        Assert.True(state.Plugins!.Single(p => p.Id == plugin.Id).Loaded);
        var failed = state.Plugins!.Single(p => p.Id == broken.Id);
        Assert.False(failed.Loaded);
        Assert.False(string.IsNullOrEmpty(failed.Error));

        var error = await Assert.ThrowsAsync<EngineException>(() => engine.OpenPluginEditorAsync(broken.Id));
        Assert.Equal("plugin_error", error.Code);
    }
}
