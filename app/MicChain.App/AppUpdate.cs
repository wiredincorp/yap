using System.Diagnostics;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace MicChain.App;

/// <summary>A semantic version such as 1.0.0 or 1.0.0-alpha.2, ordered as SemVer 2.0 orders them.</summary>
public sealed record AppVersion(int Major, int Minor, int Patch, string[] PreRelease) : IComparable<AppVersion>
{
    public bool IsPreRelease => PreRelease.Length > 0;

    public static bool TryParse(string? text, out AppVersion version)
    {
        version = new(0, 0, 0, []);
        var match = Regex.Match(text?.Trim() ?? "", @"^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$");
        if (!match.Success) { return false; }
        version = new(int.Parse(match.Groups[1].Value), int.Parse(match.Groups[2].Value), int.Parse(match.Groups[3].Value),
            match.Groups[4].Success ? match.Groups[4].Value.Split('.') : []);
        return true;
    }

    public int CompareTo(AppVersion? other)
    {
        if (other is null) { return 1; }
        var core = (Major, Minor, Patch).CompareTo((other.Major, other.Minor, other.Patch));
        if (core != 0) { return core; }
        // A release outranks its pre-releases.
        if (IsPreRelease != other.IsPreRelease) { return IsPreRelease ? -1 : 1; }
        for (var i = 0; i < Math.Min(PreRelease.Length, other.PreRelease.Length); i++)
        {
            var (a, b) = (PreRelease[i], other.PreRelease[i]);
            var (aNumber, bNumber) = (int.TryParse(a, out var x), int.TryParse(b, out var y));
            var order = aNumber && bNumber ? x.CompareTo(y) : aNumber ? -1 : bNumber ? 1 : string.CompareOrdinal(a, b);
            if (order != 0) { return Math.Sign(order); }
        }
        return PreRelease.Length.CompareTo(other.PreRelease.Length);
    }

    public override string ToString() => $"{Major}.{Minor}.{Patch}" + (IsPreRelease ? "-" + string.Join('.', PreRelease) : "");
}

/// <summary>An installer on GitHub Releases that is newer than the running app.</summary>
public sealed record AppRelease(AppVersion Version, string AssetName, Uri Download, string Sha256);

public enum UpdateStage { Idle, Checking, UpToDate, Downloading, Ready, Failed, NotInstalled }

/// <summary>Which releases the updater installs: stable ones only, or pre-releases as well.</summary>
public enum UpdateChannel { Stable, PreRelease }

public static class UpdateChannels
{
    /// <summary>
    /// The saved channel, or the running build's own when none is saved: a
    /// pre-release build follows pre-releases and a stable build stays on stable.
    /// </summary>
    public static UpdateChannel Resolve(string? saved, AppVersion current) =>
        Enum.TryParse<UpdateChannel>(saved, ignoreCase: true, out var channel) && Enum.IsDefined(channel) ? channel
            : current.IsPreRelease ? UpdateChannel.PreRelease : UpdateChannel.Stable;
}

/// <summary>
/// Updates an installed yap the way T3 Code does: it checks GitHub Releases in
/// the background, downloads the newer installer, verifies it against the
/// SHA-256 digest GitHub publishes for the asset, and then waits. The app
/// offers "Restart to update", and otherwise installs it when yap quits.
/// The installer runs silently and per user, so no prompt appears.
/// </summary>
public sealed class AppUpdater(AppVersion current, string installDirectory, HttpClient http, string updatesDirectory, UpdateChannel? channel = null)
{
    public const string Repository = "wiredincorp/yap";
    private static readonly Uri Feed = new($"https://api.github.com/repos/{Repository}/releases?per_page=30");
    private const string DownloadPrefix = $"https://github.com/{Repository}/releases/download/";
    private static readonly Regex InstallerName = new(@"^yap-setup-[0-9A-Za-z.+-]+-x64(?:-unsigned)?\.exe$", RegexOptions.IgnoreCase);

    public AppVersion Current { get; } = current;
    public UpdateChannel Channel { get; private set; } = channel ?? UpdateChannels.Resolve(null, current);
    public UpdateStage Stage { get; private set; } = UpdateStage.Idle;
    public AppRelease? Available { get; private set; }
    public string? ReadyInstaller { get; private set; }
    public string? Error { get; private set; }
    public event EventHandler? Changed;

    /// <summary>Only an installed copy updates itself: a build run from its output folder has no uninstaller beside it.</summary>
    public bool IsInstalled => File.Exists(Path.Combine(installDirectory, "unins000.exe"));

    public static string DefaultUpdatesDirectory => Path.Combine(
        Environment.GetEnvironmentVariable("LOCALAPPDATA") ?? Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "MicChain", "updates");

    /// <summary>
    /// The newest release worth installing, or null. Pre-releases are offered
    /// only on the pre-release channel, which is the default for a pre-release
    /// build (see <see cref="UpdateChannels.Resolve"/>). Nothing older than the
    /// running version is offered, so a pre-release build on the stable channel
    /// waits for a newer stable release. A release counts only with an x64
    /// installer asset from this repository and a SHA-256 digest to check it against.
    /// </summary>
    public static AppRelease? Pick(JsonElement releases, AppVersion current, UpdateChannel? channel = null)
    {
        var preReleases = (channel ?? UpdateChannels.Resolve(null, current)) == UpdateChannel.PreRelease;
        AppRelease? best = null;
        foreach (var release in releases.EnumerateArray())
        {
            if (Bool(release, "draft") || (Bool(release, "prerelease") && !preReleases)) { continue; }
            if (!release.TryGetProperty("tag_name", out var tag) || !AppVersion.TryParse(tag.GetString(), out var version)) { continue; }
            if (version.IsPreRelease && !preReleases) { continue; }
            if (version.CompareTo(current) <= 0 || (best is not null && version.CompareTo(best.Version) <= 0)) { continue; }
            if (!release.TryGetProperty("assets", out var assets) || assets.ValueKind != JsonValueKind.Array) { continue; }
            foreach (var asset in assets.EnumerateArray())
            {
                var name = Text(asset, "name");
                var url = Text(asset, "browser_download_url");
                var digest = Text(asset, "digest");
                if (name is null || !InstallerName.IsMatch(name) || url is null || !url.StartsWith(DownloadPrefix, StringComparison.Ordinal)) { continue; }
                if (digest is null || !Regex.IsMatch(digest, "^sha256:[0-9a-fA-F]{64}$")) { continue; }
                best = new(version, name, new Uri(url), digest["sha256:".Length..].ToLowerInvariant());
                break;
            }
        }
        return best;
    }

    /// <summary>Checks for a newer release and downloads it. Safe to call again at any time.</summary>
    public async Task CheckAsync(CancellationToken token)
    {
        if (Stage is UpdateStage.Checking or UpdateStage.Downloading or UpdateStage.Ready) { return; }
        if (!IsInstalled) { Set(UpdateStage.NotInstalled); return; }
        Set(UpdateStage.Checking);
        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Get, Feed);
            request.Headers.Accept.Add(new MediaTypeWithQualityHeaderValue("application/vnd.github+json"));
            using var response = await http.SendAsync(request, token);
            response.EnsureSuccessStatusCode();
            using var document = await JsonDocument.ParseAsync(await response.Content.ReadAsStreamAsync(token), cancellationToken: token);
            var picked = Channel;
            Available = Pick(document.RootElement, Current, picked);
            if (Available is not { } release) { Set(UpdateStage.UpToDate); return; }
            Set(UpdateStage.Downloading);
            ReadyInstaller = await DownloadAsync(release, token);
            // The channel changed while this downloaded: check again on the new one.
            if (Channel != picked) { Forget(); Set(UpdateStage.Idle); await CheckAsync(token); return; }
            Set(UpdateStage.Ready);
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { Set(UpdateStage.Idle); }
        catch (Exception e) when (e is HttpRequestException or IOException or JsonException or InvalidDataException or UnauthorizedAccessException or TaskCanceledException)
        {
            Error = e.Message;
            Set(UpdateStage.Failed);
        }
    }

    /// <summary>
    /// Switches channel. An update already found on the old channel is dropped
    /// (a pre-release must not install after choosing stable), and the caller
    /// checks again. A check or download in progress finishes on its own and
    /// then checks the new channel.
    /// </summary>
    public void SetChannel(UpdateChannel channel)
    {
        if (Channel == channel) { return; }
        Channel = channel;
        if (Stage is UpdateStage.Ready or UpdateStage.UpToDate) { Forget(); Set(UpdateStage.Idle); }
    }

    private void Forget()
    {
        Available = null;
        ReadyInstaller = null;
    }

    /// <summary>Downloads beside a ".partial" name and keeps the file only when its SHA-256 matches.</summary>
    private async Task<string> DownloadAsync(AppRelease release, CancellationToken token)
    {
        Directory.CreateDirectory(updatesDirectory);
        var target = Path.Combine(updatesDirectory, release.AssetName);
        foreach (var old in Directory.EnumerateFiles(updatesDirectory))
        {
            if (!string.Equals(old, target, StringComparison.OrdinalIgnoreCase)) { TryDelete(old); }
        }
        if (File.Exists(target) && await HashAsync(target, token) == release.Sha256) { return target; }
        var partial = target + ".partial";
        await using (var file = new FileStream(partial, FileMode.Create, FileAccess.Write, FileShare.None))
        {
            using var response = await http.GetAsync(release.Download, HttpCompletionOption.ResponseHeadersRead, token);
            response.EnsureSuccessStatusCode();
            await (await response.Content.ReadAsStreamAsync(token)).CopyToAsync(file, token);
        }
        if (await HashAsync(partial, token) != release.Sha256)
        {
            TryDelete(partial);
            throw new InvalidDataException("The downloaded installer did not match its published SHA-256.");
        }
        File.Move(partial, target, true);
        return target;
    }

    public static async Task<string> HashAsync(string path, CancellationToken token)
    {
        await using var file = File.OpenRead(path);
        return Convert.ToHexStringLower(await SHA256.HashDataAsync(file, token));
    }

    /// <summary>
    /// Runs the verified installer silently. It closes what is left of yap
    /// through Restart Manager, replaces the files and, with <paramref name="relaunch"/>,
    /// starts yap again. Returns false when there is nothing to install.
    /// </summary>
    public bool Install(bool relaunch)
    {
        if (Stage != UpdateStage.Ready || ReadyInstaller is not { } installer || !File.Exists(installer)) { return false; }
        var arguments = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCANCEL /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS" + (relaunch ? " /RELAUNCH=1" : "");
        try
        {
            Process.Start(new ProcessStartInfo(installer, arguments) { UseShellExecute = false, WorkingDirectory = updatesDirectory });
            return true;
        }
        catch (Exception e) when (e is System.ComponentModel.Win32Exception or IOException)
        {
            Error = e.Message;
            Set(UpdateStage.Failed);
            return false;
        }
    }

    private void Set(UpdateStage stage)
    {
        if (stage != UpdateStage.Failed) { Error = null; }
        Stage = stage;
        Changed?.Invoke(this, EventArgs.Empty);
    }

    private static bool Bool(JsonElement element, string name) =>
        element.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.True;
    private static string? Text(JsonElement element, string name) =>
        element.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString() : null;
    private static void TryDelete(string path)
    {
        try { File.Delete(path); } catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
    }
}
