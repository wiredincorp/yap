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
    public string PluginPaths { get; set; } = string.Empty;
    public double Width { get; set; } = 1180;
    public double Height { get; set; } = 760;
    /// <summary>Width of the effect list beside the editor pane, in logical pixels.</summary>
    public double ChainWidth { get; set; } = 340;
    /// <summary>The user closed the mixer's "other apps cannot hear yap yet" notice.</summary>
    public bool CableHintDismissed { get; set; }
    /// <summary>
    /// The output yap used before it was sent to a virtual cable, so it can go
    /// back there: an endpoint id, "" for Windows default, null when unknown.
    /// </summary>
    public string? OutputBeforeCable { get; set; }
    /// <summary>Download new versions in the background and install them on restart or quit.</summary>
    public bool AutoUpdate { get; set; } = true;
    /// <summary>The preset last loaded or saved; built-in ones start with "built-in:".</summary>
    public string? Preset { get; set; }
    /// <summary>
    /// The footer's parts in the user's order (<see cref="FooterLayout"/> ids);
    /// null for the default. Unknown ids are ignored and missing ones keep their default place.
    /// </summary>
    public string[]? FooterOrder { get; set; }
    /// <summary>Footer parts the user hid (<see cref="FooterLayout"/> ids); null when none are.</summary>
    public string[]? FooterHidden { get; set; }

    public static string FilePath => Path.Combine(
        Environment.GetEnvironmentVariable("APPDATA") ?? Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "MicChain", "ui.json");

    /// <param name="acrylicSupported">
    /// Whether this session can show Acrylic. The Gradient background is gone:
    /// a ui.json that chose it moves to Acrylic, or to Solid without Acrylic.
    /// </param>
    public static UiPreferences Load(bool acrylicSupported)
    {
        try
        {
            var value = JsonSerializer.Deserialize(File.ReadAllText(FilePath), UiJsonContext.Default.UiPreferences) ?? new();
            return Normalize(value, acrylicSupported);
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException) { return new(); }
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
        ChainWidth = Math.Clamp(value.ChainWidth is 0 ? 340 : value.ChainWidth, 240, 1600)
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

    public void Save()
    {
        Directory.CreateDirectory(Path.GetDirectoryName(FilePath)!);
        var temporary = FilePath + ".tmp";
        File.WriteAllText(temporary, JsonSerializer.Serialize(this, UiJsonContext.Default.UiPreferences));
        File.Move(temporary, FilePath, true);
    }
}

[JsonSerializable(typeof(UiPreferences))]
internal sealed partial class UiJsonContext : JsonSerializerContext;
