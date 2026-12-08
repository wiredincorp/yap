namespace MicChain.App;

/// <summary>Adding files to the soundboard: Windows decodes them (not in the tests, which have no media stack).</summary>
public sealed partial class SoundboardStore
{
    /// <summary>
    /// Converts any audio file Windows can decode into a 48 kHz stereo WAV in
    /// the folder and adds it. A WAV yap reads directly is copied when
    /// Windows cannot convert it.
    /// </summary>
    public async Task<SoundClip> ImportAsync(string path)
    {
        if (_clips.Count >= MaxSounds) { throw new InvalidOperationException($"The soundboard holds up to {MaxSounds} sounds."); }
        Directory.CreateDirectory(Folder);
        var file = Guid.NewGuid().ToString("N") + ".wav";
        var target = System.IO.Path.Combine(Folder, file);
        try
        {
            await TranscodeAsync(path, target);
        }
        catch (Exception error) when (error is not OperationCanceledException)
        {
            if (!path.EndsWith(".wav", StringComparison.OrdinalIgnoreCase) || WaveFile.Read(path) is null)
            {
                try { System.IO.File.Delete(target); } catch (IOException) { }
                throw new InvalidOperationException($"Windows can't read {System.IO.Path.GetFileName(path)}.", error);
            }
            System.IO.File.Copy(path, target, overwrite: true);
        }
        var wave = WaveFile.Read(target) ?? throw new InvalidOperationException($"{System.IO.Path.GetFileName(path)} has no sound.");
        if (wave.Frames == 0)
        {
            try { System.IO.File.Delete(target); } catch (IOException) { }
            throw new InvalidOperationException($"{System.IO.Path.GetFileName(path)} has no sound.");
        }
        return Add(NameFor(path), file, wave.DurationMs);
    }

    private static async Task TranscodeAsync(string source, string target)
    {
        var input = await Windows.Storage.StorageFile.GetFileFromPathAsync(source);
        var folder = await Windows.Storage.StorageFolder.GetFolderFromPathAsync(System.IO.Path.GetDirectoryName(target)!);
        var output = await folder.CreateFileAsync(System.IO.Path.GetFileName(target), Windows.Storage.CreationCollisionOption.ReplaceExisting);
        var profile = Windows.Media.MediaProperties.MediaEncodingProfile.CreateWav(Windows.Media.MediaProperties.AudioEncodingQuality.High);
        profile.Audio = Windows.Media.MediaProperties.AudioEncodingProperties.CreatePcm(48000, 2, 16);
        var transcoder = new Windows.Media.Transcoding.MediaTranscoder();
        var prepared = await transcoder.PrepareFileTranscodeAsync(input, output, profile);
        if (!prepared.CanTranscode) { throw new InvalidOperationException($"Windows can't convert this file ({prepared.FailureReason})."); }
        await prepared.TranscodeAsync();
    }
}
