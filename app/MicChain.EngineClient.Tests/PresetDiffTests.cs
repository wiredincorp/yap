using System.Text.Json;
using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class PresetDiffTests
{
    [Fact]
    public void Identical_chains_and_tiny_float_differences_do_not_report_changes()
    {
        var a = new ChainConfig(false,
        [
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 2f },
            new EffectConfig
            {
                Kind = EffectKind.Equalizer,
                Bands = [new EqBand { Shape = EqShape.Bell, FrequencyHz = 250f, GainDb = -1.5f, Q = 1.2f }],
            },
        ]);
        var b = new ChainConfig(false,
        [
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 2.0001f },
            new EffectConfig
            {
                Kind = EffectKind.Equalizer,
                Bands = [new EqBand { Shape = EqShape.Bell, FrequencyHz = 250.0001f, GainDb = -1.5001f, Q = 1.2f }],
            },
        ]);

        Assert.False(PresetDiff.Differs(a, b));
        Assert.Empty(PresetDiff.Changes(a, b));
    }

    [Fact]
    public void Parameter_and_chain_edits_are_described_in_plain_words()
    {
        var preset = new ChainConfig(false,
        [
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 0f },
            new EffectConfig { Kind = EffectKind.HighPass, FrequencyHz = 80f, SlopeDb = 12f },
            new EffectConfig { Kind = EffectKind.Compressor, Ratio = 3f, ThresholdDb = -18f },
            new EffectConfig { Kind = EffectKind.Gate, Enabled = true, VoiceAware = false },
        ]);
        var edited = new ChainConfig(true,
        [
            new EffectConfig { Kind = EffectKind.Compressor, Ratio = 4f, ThresholdDb = -18f },
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 2f },
            new EffectConfig { Kind = EffectKind.HighPass, FrequencyHz = 100f, SlopeDb = 24f },
            new EffectConfig { Kind = EffectKind.Limiter, CeilingDb = -1f },
        ]);

        var changes = PresetDiff.Changes(preset, edited);
        Assert.True(PresetDiff.Differs(preset, edited));
        Assert.Contains("Effects bypassed", changes);
        Assert.Contains("Removed Gate", changes);
        Assert.Contains("Added Limiter", changes);
        Assert.Contains("Effects reordered", changes);
        Assert.Contains("Gain 0.0 dB → +2.0 dB", changes);
        Assert.Contains("High-pass 80 Hz → 100 Hz", changes);
        Assert.Contains("High-pass slope 12 → 24 dB/oct", changes);
        Assert.Contains("Compressor ratio 3:1 → 4:1", changes);
        Assert.Equal(2, PresetDiff.Changes(preset, edited, limit: 2).Count);
    }

    [Fact]
    public void Equalizer_and_duplicate_effects_report_targeted_changes()
    {
        var preset = new ChainConfig(false,
        [
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 0f },
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 1f },
            new EffectConfig
            {
                Kind = EffectKind.Equalizer,
                Bands = [new EqBand { Shape = EqShape.Bell, FrequencyHz = 1000f, GainDb = 0f }],
            },
        ]);
        var edited = new ChainConfig(false,
        [
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 0f },
            new EffectConfig { Kind = EffectKind.Gain, GainDb = 3f },
            new EffectConfig
            {
                Kind = EffectKind.Equalizer,
                Bands = [new EqBand { Shape = EqShape.Bell, FrequencyHz = 2500f, GainDb = 2.5f }],
            },
        ]);

        var changes = PresetDiff.Changes(preset, edited);
        Assert.Contains("Gain 2 +1.0 dB → +3.0 dB", changes);
        Assert.Contains("EQ band 1 1 kHz 0.0 dB → 2.5 kHz +2.5 dB", changes);
    }

    [Fact]
    public void Save_names_normalize_and_copy_names_avoid_collisions()
    {
        Assert.Null(PresetDiff.SaveName(null));
        Assert.Null(PresetDiff.SaveName("   !!!   "));
        Assert.Equal("clean-voice-copy", PresetDiff.SaveName("  Clean Voice copy! "));
        Assert.Equal("cafe-mic_2", PresetDiff.SaveName("Café Mic_2"));
        Assert.Equal(PresetDiff.MaxName, PresetDiff.SaveName(new string('a', 90))!.Length);

        var taken = new HashSet<string>(["stream-copy", "stream-copy-2"]);
        Assert.Equal("stream-copy-3", PresetDiff.CopyName("Stream", taken));
        Assert.Equal("voice-copy", PresetDiff.CopyName("voice", taken));
        var longest = new string('a', PresetDiff.MaxName);
        var first = PresetDiff.CopyName(longest, [longest]);
        Assert.Equal(longest[..^5] + "-copy", first);
        Assert.Equal(longest[..^7] + "-copy-2", PresetDiff.CopyName(longest, [longest, first]));
    }

    [Fact]
    public async Task Preset_files_of_any_size_are_read_and_renaming_keeps_base64_compact()
    {
        var json = """{"version":1,"name":"voice","chain":{"effects":[]},"state":"STATE"}"""
            .Replace("STATE", new string('+', 128 * 1024));
        var renamed = PresetDocuments.WithName(json, "copy");
        Assert.NotNull(renamed);
        Assert.Contains(new string('+', 128 * 1024), renamed);

        var bytes = System.Text.Encoding.UTF8.GetBytes("é".PadRight(5 * 1024 * 1024));
        using var exact = new MemoryStream(bytes);
        Assert.Equal(5 * 1024 * 1024, (await PresetDocuments.ReadAsync(exact)).Length);
        using var bom = new MemoryStream([.. System.Text.Encoding.UTF8.Preamble, .. System.Text.Encoding.UTF8.GetBytes("{\"version\":1}")]);
        Assert.Equal("{\"version\":1}", await PresetDocuments.ReadAsync(bom));
        using var malformed = new MemoryStream([0xff]);
        await Assert.ThrowsAsync<System.Text.DecoderFallbackException>(() => PresetDocuments.ReadAsync(malformed));
    }

    [Fact]
    public void Age_formats_relative_times()
    {
        var now = new DateTimeOffset(2026, 6, 15, 12, 0, 0, TimeSpan.Zero);
        Assert.Equal(string.Empty, PresetDiff.Age(0, now));
        Assert.Equal("just now", PresetDiff.Age(now.AddSeconds(-20).ToUnixTimeMilliseconds(), now));
        Assert.Equal("5 min ago", PresetDiff.Age(now.AddMinutes(-5).ToUnixTimeMilliseconds(), now));
        Assert.Equal("1 hour ago", PresetDiff.Age(now.AddHours(-1).ToUnixTimeMilliseconds(), now));
        Assert.Equal("3 hours ago", PresetDiff.Age(now.AddHours(-3).ToUnixTimeMilliseconds(), now));
        Assert.Equal("yesterday", PresetDiff.Age(now.AddHours(-30).ToUnixTimeMilliseconds(), now));
        Assert.Equal("4 days ago", PresetDiff.Age(now.AddDays(-4).ToUnixTimeMilliseconds(), now));
    }

    [Fact]
    public void Preset_documents_preserve_version_and_chain_when_created_or_renamed()
    {
        var chain = new ChainConfig(false, [new EffectConfig { Kind = EffectKind.Gain, GainDb = -3.5f }]);
        var json = PresetDocuments.Create("stream", chain);
        Assert.Equal("stream", PresetDocuments.Name(json));
        Assert.Equal(chain.Effects, PresetDocuments.Chain(json)!.Effects);

        using (var doc = JsonDocument.Parse(json))
        {
            Assert.Equal(1, doc.RootElement.GetProperty("version").GetInt32());
        }

        // Extra fields (such as opaque plugin state or future metadata) survive renaming.
        var withExtra = json.Replace("\"version\": 1,", "\"version\": 1,\n  \"extra\": \"keep\",");
        var renamed = PresetDocuments.WithName(withExtra, "podcast");
        Assert.NotNull(renamed);
        Assert.Equal("podcast", PresetDocuments.Name(renamed!));
        Assert.Contains("\"extra\": \"keep\"", renamed);
        Assert.Equal(chain.Effects, PresetDocuments.Chain(renamed!)!.Effects);
        Assert.Null(PresetDocuments.Name("not json"));
        Assert.Null(PresetDocuments.WithName("not json", "x"));
    }
}
