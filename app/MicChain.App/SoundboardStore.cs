using System.Text.Json;
using System.Text.Json.Serialization;

namespace MicChain.App;

/// <summary>
/// A soundboard sound: a WAV file in the soundboard folder, a name, the part
/// of it that plays (the trim) and its volume. Times are in milliseconds;
/// no <see cref="EndMs"/> plays to the end.
/// </summary>
public sealed record SoundClip(string Id, string Name, string File, double DurationMs, double StartMs = 0, double? EndMs = null, double Volume = 1.0)
{
    [JsonIgnore] public double PlayEndMs => Math.Clamp(EndMs ?? DurationMs, 0, DurationMs);
    [JsonIgnore] public double PlayStartMs => Math.Clamp(StartMs, 0, PlayEndMs);
    [JsonIgnore] public double LengthMs => PlayEndMs - PlayStartMs;
    [JsonIgnore] public bool Trimmed => PlayStartMs > 0 || PlayEndMs < DurationMs;
}

public sealed record SoundboardDocument(IReadOnlyList<SoundClip> Sounds, double Volume = 1.0);

[JsonSourceGenerationOptions(WriteIndented = true, PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(SoundboardDocument))]
internal sealed partial class SoundboardJsonContext : JsonSerializerContext;

/// <summary>
/// The soundboard's list, kept as soundboard.json beside the sounds. Added
/// files are converted to WAV there once, so the engine reads one format and
/// the original can move or go.
/// </summary>
public sealed partial class SoundboardStore
{
    public const int MaxSounds = 96;
    private readonly List<SoundClip> _clips = [];

    public SoundboardStore(string folder) { Folder = folder; }

    public string Folder { get; }
    public IReadOnlyList<SoundClip> Clips => _clips;
    public double Volume { get; set; } = 1.0;

    public static string DefaultFolder => System.IO.Path.Combine(
        Environment.GetEnvironmentVariable("APPDATA") ?? Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "MicChain", "Soundboard");

    private string ListPath => System.IO.Path.Combine(Folder, "soundboard.json");

    public string PathOf(SoundClip clip) => System.IO.Path.Combine(Folder, clip.File);

    public static SoundboardStore Load(string folder)
    {
        var store = new SoundboardStore(folder);
        try
        {
            if (System.IO.File.Exists(store.ListPath)
                && JsonSerializer.Deserialize(System.IO.File.ReadAllText(store.ListPath), SoundboardJsonContext.Default.SoundboardDocument) is { } document)
            {
                // A sound whose file is gone has nothing left to play.
                store._clips.AddRange(document.Sounds.Where(clip => clip.Id.Length > 0 && System.IO.File.Exists(store.PathOf(clip))));
                store.Volume = Math.Clamp(document.Volume, 0, 2);
            }
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException) { }
        return store;
    }

    public void Save()
    {
        try
        {
            Directory.CreateDirectory(Folder);
            var temporary = ListPath + ".tmp";
            System.IO.File.WriteAllText(temporary, JsonSerializer.Serialize(new SoundboardDocument(_clips.ToArray(), Volume), SoundboardJsonContext.Default.SoundboardDocument));
            System.IO.File.Move(temporary, ListPath, overwrite: true);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
    }

    /// <summary>A new sound for a WAV file already in the folder.</summary>
    public SoundClip Add(string name, string file, double durationMs)
    {
        var clip = new SoundClip(Guid.NewGuid().ToString("N"), name, file, durationMs);
        _clips.Add(clip);
        Save();
        return clip;
    }

    public void Update(SoundClip clip)
    {
        var index = _clips.FindIndex(c => c.Id == clip.Id);
        if (index < 0) { return; }
        _clips[index] = clip;
        Save();
    }

    public void Remove(string id)
    {
        var index = _clips.FindIndex(c => c.Id == id);
        if (index < 0) { return; }
        var clip = _clips[index];
        _clips.RemoveAt(index);
        Save();
        try { System.IO.File.Delete(PathOf(clip)); } catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
    }

    public void Move(string id, int to)
    {
        var index = _clips.FindIndex(c => c.Id == id);
        if (index < 0) { return; }
        var clip = _clips[index];
        _clips.RemoveAt(index);
        _clips.Insert(Math.Clamp(to, 0, _clips.Count), clip);
        Save();
    }

    /// <summary>A name for a sound from its file: the file name without extension, tidied.</summary>
    public static string NameFor(string path)
    {
        var name = System.IO.Path.GetFileNameWithoutExtension(path).Replace('_', ' ').Replace('-', ' ').Trim();
        while (name.Contains("  ", StringComparison.Ordinal)) { name = name.Replace("  ", " ", StringComparison.Ordinal); }
        return name.Length == 0 ? "Sound" : name.Length > 48 ? name[..48].TrimEnd() : name;
    }

    /// <summary>Files the soundboard takes: anything Windows decodes; these are offered in the picker.</summary>
    public static readonly string[] Extensions = [".wav", ".mp3", ".m4a", ".aac", ".wma", ".flac", ".ogg", ".opus", ".mp4"];
}

/// <summary>A WAV file's audio, enough to draw it and know its length.</summary>
public sealed record WaveFile(int Rate, int Channels, float[] Samples)
{
    public int Frames => Channels == 0 ? 0 : Samples.Length / Channels;
    public double DurationMs => Rate == 0 ? 0 : Frames * 1000.0 / Rate;

    /// <summary>Reads 8, 16, 24 or 32-bit PCM and 32-bit float WAV, plain or extensible; null for anything else.</summary>
    public static WaveFile? Read(string path)
    {
        try { return Parse(System.IO.File.ReadAllBytes(path)); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException) { return null; }
    }

    public static WaveFile? Parse(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length < 12 || !bytes[..4].SequenceEqual("RIFF"u8) || !bytes[8..12].SequenceEqual("WAVE"u8)) { return null; }
        (int Tag, int Channels, int Rate, int Bits)? format = null;
        ReadOnlySpan<byte> data = default;
        var found = false;
        var at = 12;
        while (at + 8 <= bytes.Length)
        {
            var size = (int)Math.Min(BitConverter.ToUInt32(bytes[(at + 4)..]), int.MaxValue - 16);
            var body = at + 8;
            var end = (int)Math.Min((long)body + size, bytes.Length);
            if (bytes[at..(at + 4)].SequenceEqual("fmt "u8) && end - body >= 16)
            {
                int tag = BitConverter.ToUInt16(bytes[body..]);
                if (tag == 0xFFFE && end - body >= 26) { tag = BitConverter.ToUInt16(bytes[(body + 24)..]); }
                format = (tag, BitConverter.ToUInt16(bytes[(body + 2)..]), (int)BitConverter.ToUInt32(bytes[(body + 4)..]), BitConverter.ToUInt16(bytes[(body + 14)..]));
            }
            else if (bytes[at..(at + 4)].SequenceEqual("data"u8))
            {
                data = bytes[body..end];
                found = true;
            }
            at = body + size + (size & 1);
        }
        if (format is not { } f || !found || f.Channels == 0 || f.Rate is < 8000 or > 384000) { return null; }
        float[] samples;
        switch (f.Tag, f.Bits)
        {
            case (1, 8):
                samples = new float[data.Length];
                for (var i = 0; i < samples.Length; i++) { samples[i] = (data[i] - 128) / 128f; }
                break;
            case (1, 16):
                samples = new float[data.Length / 2];
                for (var i = 0; i < samples.Length; i++) { samples[i] = BitConverter.ToInt16(data[(2 * i)..]) / 32768f; }
                break;
            case (1, 24):
                samples = new float[data.Length / 3];
                for (var i = 0; i < samples.Length; i++) { samples[i] = ((data[3 * i] << 8 | data[3 * i + 1] << 16 | data[3 * i + 2] << 24) >> 8) / 8388608f; }
                break;
            case (1, 32):
                samples = new float[data.Length / 4];
                for (var i = 0; i < samples.Length; i++) { samples[i] = BitConverter.ToInt32(data[(4 * i)..]) / 2147483648f; }
                break;
            case (3, 32):
                samples = new float[data.Length / 4];
                for (var i = 0; i < samples.Length; i++) { samples[i] = BitConverter.ToSingle(data[(4 * i)..]); }
                break;
            default:
                return null;
        }
        var whole = samples.Length / f.Channels * f.Channels;
        return new WaveFile(f.Rate, f.Channels, whole == samples.Length ? samples : samples[..whole]);
    }

    /// <summary>The loudest sample of each of <paramref name="buckets"/> equal slices, 0 to 1.</summary>
    public float[] Peaks(int buckets)
    {
        var peaks = new float[Math.Max(1, buckets)];
        var frames = Frames;
        if (frames == 0) { return peaks; }
        for (var b = 0; b < peaks.Length; b++)
        {
            var from = (int)((long)frames * b / peaks.Length);
            var to = Math.Max(from + 1, (int)((long)frames * (b + 1) / peaks.Length));
            var peak = 0f;
            for (var i = from * Channels; i < Math.Min(to, frames) * Channels; i++) { peak = Math.Max(peak, Math.Abs(Samples[i])); }
            peaks[b] = Math.Min(1f, peak);
        }
        return peaks;
    }
}
