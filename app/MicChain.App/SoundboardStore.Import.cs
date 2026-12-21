namespace MicChain.App;

/// <summary>Adding files to the soundboard: Windows decodes them (not in the tests, which have no media stack).</summary>
public sealed partial class SoundboardStore
{
    /// <summary>
    /// Converts any audio file Windows can decode, or the sound of a video,
    /// into a 48 kHz stereo WAV in the folder and adds it. A WAV yap reads
    /// directly is copied when Windows cannot convert it.
    /// <paramref name="progress"/> hears 0 to 1 as the conversion goes.
    /// </summary>
    public async Task<SoundClip> ImportAsync(string path, IProgress<double>? progress = null, CancellationToken cancellationToken = default)
    {
        if (_clips.Count >= MaxSounds) { throw new InvalidOperationException($"The soundboard holds up to {MaxSounds} sounds."); }
        Directory.CreateDirectory(Folder);
        var file = Guid.NewGuid().ToString("N") + ".wav";
        var target = System.IO.Path.Combine(Folder, file);
        var name = System.IO.Path.GetFileName(path);
        try
        {
            await TranscodeAsync(path, target, progress, cancellationToken);
        }
        catch (NoAudioTrackException)
        {
            Delete(target);
            throw new InvalidOperationException($"{name} has no sound to add.");
        }
        catch (OperationCanceledException)
        {
            Delete(target);
            throw;
        }
        catch (Exception error)
        {
            if (!path.EndsWith(".wav", StringComparison.OrdinalIgnoreCase) || WaveFile.Read(path) is null)
            {
                Delete(target);
                throw new InvalidOperationException(IsVideo(path)
                    ? $"Windows can't read the sound in {name}. It may need a video extension from the Microsoft Store."
                    : $"Windows can't read {name}.", error);
            }
            System.IO.File.Copy(path, target, overwrite: true);
        }
        var wave = WaveFile.Read(target);
        if (wave is not { Frames: > 0 })
        {
            Delete(target);
            throw new InvalidOperationException($"{name} has no sound.");
        }
        return Add(NameFor(path), file, wave.DurationMs);
    }

    private sealed class NoAudioTrackException() : Exception("The file has no audio track.");

    private static async Task TranscodeAsync(string source, string target, IProgress<double>? progress, CancellationToken cancellationToken)
    {
        // StorageFile wants a full path with backslashes.
        var input = await Windows.Storage.StorageFile.GetFileFromPathAsync(System.IO.Path.GetFullPath(source));
        // A video (or anything else) with no audio stream has nothing to add:
        // say so rather than "can't read". Unknown here means let the transcoder try.
        Windows.Media.MediaProperties.MediaEncodingProfile? found = null;
        try { found = await Windows.Media.MediaProperties.MediaEncodingProfile.CreateFromFileAsync(input); }
        catch (Exception e) when (e is System.Runtime.InteropServices.COMException or ArgumentException or InvalidOperationException) { }
        if (found is { Audio: null, Video: not null }) { throw new NoAudioTrackException(); }

        var folder = await Windows.Storage.StorageFolder.GetFolderFromPathAsync(System.IO.Path.GetDirectoryName(target)!);
        var output = await folder.CreateFileAsync(System.IO.Path.GetFileName(target), Windows.Storage.CreationCollisionOption.ReplaceExisting);
        var profile = Windows.Media.MediaProperties.MediaEncodingProfile.CreateWav(Windows.Media.MediaProperties.AudioEncodingQuality.High);
        profile.Audio = Windows.Media.MediaProperties.AudioEncodingProperties.CreatePcm(48000, 2, 16);
        // Audio only: a video's picture is left behind.
        profile.Video = null;
        var transcoder = new Windows.Media.Transcoding.MediaTranscoder();
        var prepared = await transcoder.PrepareFileTranscodeAsync(input, output, profile);
        if (!prepared.CanTranscode)
        {
            if (found is { Audio: null }) { throw new NoAudioTrackException(); }
            throw new InvalidOperationException($"Windows can't convert this file ({prepared.FailureReason}).");
        }
        var operation = prepared.TranscodeAsync();
        if (progress is not null) { operation.Progress = (_, percent) => progress.Report(Math.Clamp(percent / 100, 0, 1)); }
        using (cancellationToken.Register(operation.Cancel)) { await operation; }
        progress?.Report(1);
    }
}
