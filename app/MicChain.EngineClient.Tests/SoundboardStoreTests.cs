using System.Text;
using MicChain.App;
using Xunit;

namespace MicChain.EngineClient.Tests;

public sealed class SoundboardStoreTests : IDisposable
{
    private readonly string _folder = Path.Combine(Path.GetTempPath(), "yap-soundboard-" + Guid.NewGuid().ToString("N"));

    public SoundboardStoreTests() => Directory.CreateDirectory(_folder);

    public void Dispose()
    {
        try { Directory.Delete(_folder, recursive: true); } catch (IOException) { }
    }

    private string Touch(string name)
    {
        File.WriteAllBytes(Path.Combine(_folder, name), [0]);
        return name;
    }

    [Fact]
    public void Sounds_trims_and_volume_survive_a_reload()
    {
        var store = new SoundboardStore(_folder);
        var clip = store.Add("Airhorn", Touch("a.wav"), 3000);
        store.Update(clip with { StartMs = 250, EndMs = 2000, Volume = 0.5 });
        store.Volume = 1.5;
        store.Save();

        var loaded = SoundboardStore.Load(_folder);
        var only = Assert.Single(loaded.Clips);
        Assert.Equal("Airhorn", only.Name);
        Assert.Equal(250, only.StartMs);
        Assert.Equal(2000, only.EndMs);
        Assert.Equal(0.5, only.Volume);
        Assert.Equal(1.5, loaded.Volume);
    }

    [Fact]
    public void Only_what_is_chosen_is_saved()
    {
        var store = new SoundboardStore(_folder);
        store.Add("Airhorn", Touch("a.wav"), 3000);
        var json = File.ReadAllText(Path.Combine(_folder, "soundboard.json"));
        Assert.DoesNotContain("playEndMs", json);
        Assert.DoesNotContain("lengthMs", json);
        Assert.DoesNotContain("trimmed", json);
    }

    [Fact]
    public void A_sound_whose_file_is_gone_is_dropped()
    {
        var store = new SoundboardStore(_folder);
        store.Add("Kept", Touch("kept.wav"), 1000);
        store.Add("Gone", Touch("gone.wav"), 1000);
        File.Delete(Path.Combine(_folder, "gone.wav"));
        Assert.Equal(["Kept"], SoundboardStore.Load(_folder).Clips.Select(c => c.Name));
    }

    [Fact]
    public void Removing_a_sound_deletes_its_file_and_moving_reorders()
    {
        var store = new SoundboardStore(_folder);
        var a = store.Add("A", Touch("a.wav"), 1000);
        var b = store.Add("B", Touch("b.wav"), 1000);
        var c = store.Add("C", Touch("c.wav"), 1000);
        store.Move(c.Id, 0);
        Assert.Equal(["C", "A", "B"], store.Clips.Select(clip => clip.Name));
        store.Move(c.Id, 99);
        Assert.Equal(["A", "B", "C"], store.Clips.Select(clip => clip.Name));
        store.Remove(b.Id);
        Assert.False(File.Exists(Path.Combine(_folder, "b.wav")));
        Assert.Equal(["A", "C"], SoundboardStore.Load(_folder).Clips.Select(clip => clip.Name));
        Assert.True(File.Exists(store.PathOf(a)));
    }

    [Fact]
    public void A_broken_list_loads_empty()
    {
        File.WriteAllText(Path.Combine(_folder, "soundboard.json"), "{ not json");
        Assert.Empty(SoundboardStore.Load(_folder).Clips);
    }

    [Theory]
    [InlineData(@"C:\Music\air_horn-LOUD.mp3", "air horn LOUD")]
    [InlineData("  __.wav", "Sound")]
    [InlineData("a--b__c.wav", "a b c")]
    public void Names_come_from_the_file(string path, string name) => Assert.Equal(name, SoundboardStore.NameFor(path));

    [Fact]
    public void Trims_are_clamped_to_the_sound()
    {
        var clip = new SoundClip("x", "X", "x.wav", 1000, StartMs: 1500, EndMs: 4000);
        Assert.Equal(1000, clip.PlayEndMs);
        Assert.Equal(1000, clip.PlayStartMs);
        Assert.Equal(0, clip.LengthMs);
        Assert.False(new SoundClip("y", "Y", "y.wav", 1000).Trimmed);
        Assert.True(new SoundClip("z", "Z", "z.wav", 1000, EndMs: 900).Trimmed);
    }
}

public sealed class WaveFileTests
{
    private static byte[] Wave(int tag, int channels, int rate, int bits, byte[] data, bool extensible = false, bool junk = false)
    {
        using var stream = new MemoryStream();
        using var w = new BinaryWriter(stream);
        w.Write("RIFF"u8); w.Write(0); w.Write("WAVE"u8);
        if (junk) { w.Write("LIST"u8); w.Write(3); w.Write(new byte[] { 1, 2, 3, 0 }); }
        w.Write("fmt "u8);
        w.Write(extensible ? 40 : 16);
        w.Write((ushort)(extensible ? 0xFFFE : tag));
        w.Write((ushort)channels); w.Write(rate); w.Write(rate * channels * bits / 8);
        w.Write((ushort)(channels * bits / 8)); w.Write((ushort)bits);
        if (extensible) { w.Write((ushort)22); w.Write((ushort)bits); w.Write(3); w.Write((ushort)tag); w.Write(new byte[14]); }
        w.Write("data"u8); w.Write(data.Length); w.Write(data);
        return stream.ToArray();
    }

    [Fact]
    public void Reads_16_bit_stereo_and_its_length()
    {
        var data = new byte[48000 * 2 * 2];
        BitConverter.GetBytes((short)16384).CopyTo(data, 0);
        BitConverter.GetBytes((short)-32768).CopyTo(data, 2);
        var wave = WaveFile.Parse(Wave(1, 2, 48000, 16, data, junk: true))!;
        Assert.Equal(48000, wave.Rate);
        Assert.Equal(2, wave.Channels);
        Assert.Equal(48000, wave.Frames);
        Assert.Equal(1000, wave.DurationMs, 6);
        Assert.Equal(0.5f, wave.Samples[0]);
        Assert.Equal(-1f, wave.Samples[1]);
    }

    [Fact]
    public void Reads_24_bit_and_float_extensible()
    {
        var pcm = WaveFile.Parse(Wave(1, 1, 44100, 24, [0x00, 0x00, 0xC0]))!;
        Assert.Equal(-0.5f, pcm.Samples[0]);
        var floats = new byte[8];
        BitConverter.GetBytes(0.25f).CopyTo(floats, 0);
        BitConverter.GetBytes(-0.75f).CopyTo(floats, 4);
        var wave = WaveFile.Parse(Wave(3, 1, 96000, 32, floats, extensible: true))!;
        Assert.Equal([0.25f, -0.75f], wave.Samples);
    }

    [Fact]
    public void Rejects_what_it_cannot_read()
    {
        Assert.Null(WaveFile.Parse(Encoding.ASCII.GetBytes("ID3 not a wave file")));
        Assert.Null(WaveFile.Parse(Wave(85, 2, 44100, 16, new byte[16])));
        Assert.Null(WaveFile.Parse(Wave(1, 2, 1000, 16, new byte[16])));
    }

    [Fact]
    public void Peaks_are_the_loudest_of_each_slice()
    {
        var wave = new WaveFile(8000, 1, [0.1f, -0.9f, 0.2f, 0.3f]);
        Assert.Equal([0.9f, 0.3f], wave.Peaks(2));
        Assert.Equal(4, wave.Peaks(4).Length);
        Assert.Single(new WaveFile(8000, 1, []).Peaks(0));
    }
}
