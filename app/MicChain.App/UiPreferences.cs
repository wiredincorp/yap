using System.Text.Json;
using System.Text.Json.Serialization;

namespace MicChain.App;

/// <remarks>
/// Settable, not init-only: the source-generated reader fills a missing init-only
/// property with its type's default, not the initializer below. A ui.json from
/// before a setting existed must load with that setting's default (AutoUpdate on).
/// </remarks>
public sealed record UiPreferences
{
    public string Theme { get; set; } = "Dark";
    public string Background { get; set; } = "Solid";
    public string Tint { get; set; } = "#A6FF00";
    public int TintStrength { get; set; } = 20;
    public int Scale { get; set; } // 0 = system default; Windows DPI is always respected.
    public string Editor { get; set; } = "Inline";
    public bool ConfirmEffectRemoval { get; set; } = true;
    public string PluginPaths { get; set; } = string.Empty;
    public double Width { get; set; } = 1180;
    public double Height { get; set; } = 760;
    /// <summary>Width of the effect list beside the editor pane, in logical pixels.</summary>
    public double ChainWidth { get; set; } = 340;
    /// <summary>The soundboard's view (<see cref="SoundboardViewMode"/>); null for the default, Medium pads.</summary>
    public string? SoundboardView { get; set; }
    /// <summary>The user closed the mixer's "other apps cannot hear yap yet" notice.</summary>
    public bool CableHintDismissed { get; set; }
    /// <summary>
    /// The cable card's sample rate hint the user hid (<see cref="RateHint.Key"/>); null when none is.
    /// It shows again when the rates or the cable change.
    /// </summary>
    public string? RateHintDismissed { get; set; }
    /// <summary>
    /// The output yap used before it was sent to a virtual cable, so it can go
    /// back there: an endpoint id, "" for Windows default, null when unknown.
    /// </summary>
    public string? OutputBeforeCable { get; set; }
    /// <summary>Download new versions in the background and install them on restart or quit.</summary>
    public bool AutoUpdate { get; set; } = true;
    /// <summary>
    /// "Stable" or "PreRelease" (<see cref="MicChain.App.UpdateChannel"/>); null
    /// until the user picks one, which follows the running build (see <see cref="UpdateChannels.Resolve"/>).
    /// </summary>
    public string? UpdateChannel { get; set; }
    /// <summary>The preset last loaded or saved; built-in ones start with "built-in:".</summary>
    public string? Preset { get; set; }
    /// <summary>
    /// The footer's parts in the user's order (<see cref="FooterLayout"/> ids);
    /// null for the default. Unknown ids are ignored and missing ones keep their default place.
    /// </summary>
    public string[]? FooterOrder { get; set; }
    /// <summary>Footer parts the user hid (<see cref="FooterLayout"/> ids); null when none are.</summary>
    public string[]? FooterHidden { get; set; }
    /// <summary>
    /// Whether the setup guide has opened. False only on a fresh install, until it
    /// opens (see <see cref="Load(string, bool)"/>); a ui.json from before the guide
    /// has no value and loads as true, so existing users are not sent through it.
    /// </summary>
    public bool? SetupGuideSeen { get; set; }
    /// <summary>Interrupted setup can be resumed without reopening a modal on launch.</summary>
    public int? SetupStep { get; set; }
    /// <summary>
    /// Global hotkeys by action (<see cref="HotkeyAction"/>), written as "Ctrl+Alt+M";
    /// null, as in a ui.json from before hotkeys, when none are set.
    /// </summary>
    public Dictionary<string, string>? Hotkeys { get; set; }
    /// <summary>
    /// Also show yap's notifications in Windows while its window is in the
    /// background. Off by default, as in a ui.json from before the setting.
    /// </summary>
    public bool WindowsNotifications { get; set; }

    public static string FilePath => Path.Combine(
        Environment.GetEnvironmentVariable("APPDATA") ?? Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "MicChain", "ui.json");

    /// <param name="acrylicSupported">
    /// Whether this session can show Acrylic. The Gradient background is gone:
    /// a ui.json that chose it moves to Acrylic, or to Solid without Acrylic.
    /// </param>
    public static UiPreferences Load(bool acrylicSupported) => Load(FilePath, acrylicSupported);

    /// <summary>
    /// Reads <paramref name="path"/>. No file at all is a fresh install: every yap
    /// writes ui.json when its window closes, so anyone who has used it has one. The
    /// engine's settings.json is no sign of use, as the engine starts (and may write
    /// it) before the window. An unreadable file keeps the defaults without the guide.
    /// </summary>
    public static UiPreferences Load(string path, bool acrylicSupported)
    {
        try
        {
            var value = JsonSerializer.Deserialize(File.ReadAllText(path), UiJsonContext.Default.UiPreferences) ?? new();
            return Normalize(value, acrylicSupported);
        }
        catch (Exception e) when (e is FileNotFoundException or DirectoryNotFoundException) { return new() { SetupGuideSeen = false }; }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException) { return new() { SetupGuideSeen = true }; }
    }

    /// <summary>
    /// Keeps a loaded file's values to the ones this version offers. Keys this
    /// version dropped, such as the old effect list "Density", are ignored.
    /// </summary>
    public static UiPreferences Normalize(UiPreferences value, bool acrylicSupported) => value with
    {
        Scale = value.Scale is 0 or 125 or 150 ? value.Scale : 0,
        Theme = value.Theme is "Dark" or "Light" or "System" ? value.Theme : "Dark",
        Background = value.Background switch
        {
            "Solid" or "Mica" or "Mica Alt" or "Acrylic" => value.Background,
            "Gradient" when acrylicSupported => "Acrylic",
            _ => "Solid",
        },
        Tint = TryNormalizeTint(value.Tint, out var tint) ? tint : "#A6FF00",
        TintStrength = Math.Clamp(value.TintStrength, 0, 100),
        Editor = value.Editor is "Inline" or "Pop out" ? value.Editor : "Inline",
        PluginPaths = value.PluginPaths ?? string.Empty,
        Width = Math.Clamp(value.Width, 360, 2400),
        Height = Math.Clamp(value.Height, 320, 1600),
        ChainWidth = Math.Clamp(value.ChainWidth is 0 ? 340 : value.ChainWidth, 240, 1600),
        SoundboardView = SoundboardViews.Saved(SoundboardViews.Parse(value.SoundboardView)),
        // Missing: written before the guide existed, by someone already using yap.
        SetupGuideSeen = value.SetupGuideSeen ?? true,
        SetupStep = value.SetupStep is >= 1 and <= 3 ? value.SetupStep : null,
        Hotkeys = value.Hotkeys?.Where(p => !string.IsNullOrWhiteSpace(p.Key) && !string.IsNullOrWhiteSpace(p.Value))
            .ToDictionary(p => p.Key, p => p.Value.Trim()) is { Count: > 0 } hotkeys ? hotkeys : null,
    };

    public static bool TryNormalizeTint(string? input, out string normalized)
    {
        var hex = input?.Trim().TrimStart('#');
        if (hex is { Length: 6 } && hex.All(char.IsAsciiHexDigit))
        {
            normalized = "#" + hex.ToUpperInvariant();
            return true;
        }
        normalized = string.Empty;
        return false;
    }

    public void Save() => Save(FilePath);

    public void Save(string path)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        var temporary = path + ".tmp";
        File.WriteAllText(temporary, JsonSerializer.Serialize(this, UiJsonContext.Default.UiPreferences));
        File.Move(temporary, path, true);
    }
}

[JsonSerializable(typeof(UiPreferences))]
internal sealed partial class UiJsonContext : JsonSerializerContext;
