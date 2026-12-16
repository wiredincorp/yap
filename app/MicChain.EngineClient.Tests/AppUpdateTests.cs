using System.Text.Json;
using MicChain.App;
using Xunit;
namespace MicChain.EngineClient.Tests;

public sealed class AppUpdateTests
{
    private const string Digest = "sha256:" + "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

    private static AppVersion V(string text) => AppVersion.TryParse(text, out var v) ? v : throw new ArgumentException(text);

    [Theory]
    [InlineData("1.0.0-alpha.1", "1.0.0-alpha.2")]
    [InlineData("1.0.0-alpha.2", "1.0.0-alpha.10")]
    [InlineData("1.0.0-alpha.9", "1.0.0-beta.1")]
    [InlineData("1.0.0-beta.1", "1.0.0")]
    [InlineData("1.0.0", "1.0.1")]
    [InlineData("1.9.9", "1.10.0")]
    [InlineData("v1.0.0", "2.0.0-rc.1")]
    public void Versions_order_as_semver(string older, string newer)
    {
        Assert.True(V(older).CompareTo(V(newer)) < 0);
        Assert.True(V(newer).CompareTo(V(older)) > 0);
    }

    [Theory]
    [InlineData("1.0")]
    [InlineData("latest")]
    [InlineData("1.0.0-")]
    public void Malformed_versions_are_refused(string text) => Assert.False(AppVersion.TryParse(text, out _));

    private static JsonElement Releases(params object[] releases) => JsonSerializer.SerializeToElement(releases);
    private static object Release(string tag, bool prerelease = false, bool draft = false, string? name = null, string? digest = Digest, string? url = null)
    {
        var asset = name ?? $"yap-setup-{tag.TrimStart('v')}-x64-unsigned.exe";
        return new Dictionary<string, object?>
        {
            ["tag_name"] = tag, ["prerelease"] = prerelease, ["draft"] = draft,
            ["assets"] = new[]
            {
                new Dictionary<string, object?> { ["name"] = "source.zip", ["browser_download_url"] = $"https://github.com/wiredincorp/yap/releases/download/{tag}/source.zip", ["digest"] = digest },
                new Dictionary<string, object?> { ["name"] = asset, ["browser_download_url"] = url ?? $"https://github.com/wiredincorp/yap/releases/download/{tag}/{asset}", ["digest"] = digest },
            },
        };
    }

    [Fact]
    public void A_pre_release_build_gets_the_newest_release_including_pre_releases()
    {
        var pick = AppUpdater.Pick(Releases(Release("v1.0.0-alpha.3", prerelease: true), Release("v1.0.0-alpha.2", prerelease: true), Release("v1.0.0-alpha.1", prerelease: true)), V("1.0.0-alpha.1"));
        Assert.Equal("1.0.0-alpha.3", pick?.Version.ToString());
        Assert.Equal("yap-setup-1.0.0-alpha.3-x64-unsigned.exe", pick?.AssetName);
        Assert.Equal(Digest["sha256:".Length..], pick?.Sha256);
    }

    // From 1.1.0-a, an alpha is major.minor.0-a. The installed alphas (1.0.0-alpha.2 to .4) must still move to it.
    [Theory]
    [InlineData("1.0.0-alpha.2")]
    [InlineData("1.0.0-alpha.4")]
    public void Installed_alphas_update_to_the_short_alpha_scheme(string installed)
    {
        var releases = Releases(
            Release("v1.1.0-a", prerelease: true), Release("v1.0.0-alpha.4", prerelease: true), Release("v1.0.0-alpha.3", prerelease: true),
            Release("v1.0.0-alpha.2", prerelease: true), Release("v1.0.0-alpha.1", prerelease: true));
        var pick = AppUpdater.Pick(releases, V(installed));
        Assert.Equal("1.1.0-a", pick?.Version.ToString());
        Assert.Equal("yap-setup-1.1.0-a-x64-unsigned.exe", pick?.AssetName);
    }

    [Fact]
    public void Short_alphas_update_in_order()
    {
        Assert.True(V("1.0.0-alpha.4").CompareTo(V("1.1.0-a")) < 0);
        Assert.True(V("1.1.0-a").CompareTo(V("1.2.0-a")) < 0);
        Assert.True(V("1.2.0-a").CompareTo(V("1.2.0")) < 0);
        var releases = Releases(Release("v1.2.0-a", prerelease: true), Release("v1.1.0-a", prerelease: true), Release("v1.0.0-alpha.4", prerelease: true));
        Assert.Equal("1.2.0-a", AppUpdater.Pick(releases, V("1.1.0-a"))?.Version.ToString());
        Assert.Null(AppUpdater.Pick(releases, V("1.2.0-a")));
    }

    // Why the version carries a hyphen: without it the updater can't read the tag and skips the release.
    [Fact]
    public void A_suffix_without_a_hyphen_is_refused() => Assert.False(AppVersion.TryParse("1.1.0a", out _));

    [Fact]
    public void A_stable_build_never_gets_a_pre_release()
    {
        var releases = Releases(Release("v1.2.0-beta.1", prerelease: true), Release("v1.1.0"), Release("v1.0.0"));
        Assert.Equal("1.1.0", AppUpdater.Pick(releases, V("1.0.0"))?.Version.ToString());
        Assert.Null(AppUpdater.Pick(releases, V("1.1.0")));
    }

    [Theory]
    [InlineData(null, "1.3.0-a", UpdateChannel.PreRelease)]
    [InlineData(null, "1.3.0", UpdateChannel.Stable)]
    [InlineData("Stable", "1.3.0-a", UpdateChannel.Stable)]
    [InlineData("prerelease", "1.3.0", UpdateChannel.PreRelease)]
    [InlineData("Nightly", "1.3.0-a", UpdateChannel.PreRelease)]
    [InlineData("7", "1.3.0", UpdateChannel.Stable)]
    public void The_channel_follows_the_build_until_one_is_chosen(string? saved, string build, UpdateChannel expected) =>
        Assert.Equal(expected, UpdateChannels.Resolve(saved, V(build)));

    [Fact]
    public void A_stable_build_on_the_pre_release_channel_gets_pre_releases()
    {
        var releases = Releases(Release("v1.2.0-a", prerelease: true), Release("v1.1.0"));
        Assert.Equal("1.2.0-a", AppUpdater.Pick(releases, V("1.1.0"), UpdateChannel.PreRelease)?.Version.ToString());
        Assert.Null(AppUpdater.Pick(releases, V("1.1.0"), UpdateChannel.Stable));
    }

    [Fact]
    public void A_pre_release_build_on_the_stable_channel_waits_for_a_newer_stable_release()
    {
        // Never a downgrade: 1.3.0 ranks below 1.4.0-a, so it is not offered.
        var releases = Releases(Release("v1.5.0-a", prerelease: true), Release("v1.3.0"));
        Assert.Null(AppUpdater.Pick(releases, V("1.4.0-a"), UpdateChannel.Stable));
        releases = Releases(Release("v1.5.0-a", prerelease: true), Release("v1.4.0"));
        Assert.Equal("1.4.0", AppUpdater.Pick(releases, V("1.4.0-a"), UpdateChannel.Stable)?.Version.ToString());
    }

    [Fact]
    public void A_release_marked_pre_release_on_GitHub_stays_off_the_stable_channel()
    {
        var releases = Releases(Release("v1.2.0", prerelease: true));
        Assert.Null(AppUpdater.Pick(releases, V("1.1.0"), UpdateChannel.Stable));
    }

    [Fact]
    public async Task Choosing_stable_drops_a_downloaded_pre_release()
    {
        var folder = Directory.CreateTempSubdirectory("yap-update-test").FullName;
        try
        {
            File.WriteAllText(Path.Combine(folder, "unins000.exe"), "");
            const string body = "pretend installer";
            var digest = "sha256:" + Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(body)));
            var feed = JsonSerializer.Serialize(new[] { Release("v1.2.0-a", prerelease: true, digest: digest) });
            var updater = new AppUpdater(V("1.1.0-a"), folder, new HttpClient(new Serve(feed, body)), Path.Combine(folder, "updates"));
            Assert.Equal(UpdateChannel.PreRelease, updater.Channel);
            await updater.CheckAsync(CancellationToken.None);
            Assert.Equal(UpdateStage.Ready, updater.Stage);

            updater.SetChannel(UpdateChannel.Stable);
            Assert.Null(updater.Available);
            Assert.False(updater.Install(relaunch: false));
            await updater.CheckAsync(CancellationToken.None);
            Assert.Equal(UpdateStage.UpToDate, updater.Stage);
        }
        finally { Directory.Delete(folder, true); }
    }

    [Fact]
    public void Drafts_and_older_or_equal_versions_are_skipped()
    {
        Assert.Null(AppUpdater.Pick(Releases(Release("v2.0.0", draft: true), Release("v1.0.0"), Release("v0.9.0")), V("1.0.0")));
    }

    [Fact]
    public void A_release_needs_a_verifiable_installer_from_this_repository()
    {
        var current = V("1.0.0");
        Assert.Null(AppUpdater.Pick(Releases(Release("v1.1.0", digest: null)), current));
        Assert.Null(AppUpdater.Pick(Releases(Release("v1.1.0", digest: "md5:abc")), current));
        Assert.Null(AppUpdater.Pick(Releases(Release("v1.1.0", name: "yap-setup-1.1.0-arm64.exe")), current));
        Assert.Null(AppUpdater.Pick(Releases(Release("v1.1.0", url: "https://example.com/yap-setup-1.1.0-x64.exe")), current));
        Assert.Null(AppUpdater.Pick(Releases(Release("v1.1.0", url: "https://github.com/someone/yap/releases/download/v1.1.0/yap-setup-1.1.0-x64-unsigned.exe")), current));
        Assert.NotNull(AppUpdater.Pick(Releases(Release("v1.1.0", name: "yap-setup-1.1.0-x64.exe")), current));
    }

    [Fact]
    public async Task A_build_without_an_uninstaller_does_not_update_itself()
    {
        var folder = Directory.CreateTempSubdirectory("yap-update-test").FullName;
        try
        {
            var updater = new AppUpdater(V("1.0.0"), folder, new HttpClient(new RefuseAll()), Path.Combine(folder, "updates"));
            await updater.CheckAsync(CancellationToken.None);
            Assert.Equal(UpdateStage.NotInstalled, updater.Stage);
            Assert.False(updater.Install(relaunch: true));
        }
        finally { Directory.Delete(folder, true); }
    }

    [Fact]
    public async Task A_download_that_fails_its_digest_is_discarded()
    {
        var folder = Directory.CreateTempSubdirectory("yap-update-test").FullName;
        try
        {
            File.WriteAllText(Path.Combine(folder, "unins000.exe"), "");
            var feed = JsonSerializer.Serialize(new[] { Release("v1.1.0") });
            var updater = new AppUpdater(V("1.0.0"), folder, new HttpClient(new Serve(feed, "not the installer")), Path.Combine(folder, "updates"));
            await updater.CheckAsync(CancellationToken.None);
            Assert.Equal(UpdateStage.Failed, updater.Stage);
            Assert.Empty(Directory.EnumerateFiles(Path.Combine(folder, "updates")));
            Assert.False(updater.Install(relaunch: false));
        }
        finally { Directory.Delete(folder, true); }
    }

    [Fact]
    public async Task A_verified_download_is_ready_to_install()
    {
        var folder = Directory.CreateTempSubdirectory("yap-update-test").FullName;
        try
        {
            File.WriteAllText(Path.Combine(folder, "unins000.exe"), "");
            const string body = "pretend installer";
            var digest = "sha256:" + Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(body)));
            var feed = JsonSerializer.Serialize(new[] { Release("v1.1.0", digest: digest) });
            var updater = new AppUpdater(V("1.0.0"), folder, new HttpClient(new Serve(feed, body)), Path.Combine(folder, "updates"));
            await updater.CheckAsync(CancellationToken.None);
            Assert.Equal(UpdateStage.Ready, updater.Stage);
            Assert.Equal(body, File.ReadAllText(updater.ReadyInstaller!));
            Assert.EndsWith("yap-setup-1.1.0-x64-unsigned.exe", updater.ReadyInstaller);
        }
        finally { Directory.Delete(folder, true); }
    }

    private sealed class RefuseAll : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token) =>
            throw new InvalidOperationException("No request expected.");
    }

    /// <summary>The releases feed for api.github.com, the installer body for anything else.</summary>
    private sealed class Serve(string feed, string installer) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token) =>
            Task.FromResult(new HttpResponseMessage(System.Net.HttpStatusCode.OK)
            {
                Content = new StringContent(request.RequestUri!.Host == "api.github.com" ? feed : installer),
            });
    }
}
