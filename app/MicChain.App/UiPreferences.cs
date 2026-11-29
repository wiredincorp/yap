using System.Text.Json;
using System.Text.Json.Serialization;

namespace MicChain.App;

public sealed record UiPreferences
{
    public string Theme { get; init; } = "Dark";
    public string Background { get; init; } = "Solid";
    public string Tint { get; init; } = "#A6FF00";
    public int TintStrength { get; init; } = 20;
    public int Scale { get; init; } // 0 = system default; Windows DPI is always respected.
    public string Density { get; init; } = "Compact";
    public string Editor { get; init; } = "Inline";
    public string PluginPaths { get; init; } = string.Empty;
    public double Width { get; init; } = 1180;
    public double Height { get; init; } = 760;
    /// <summary>Width of the effect list beside the editor pane, in logical pixels.</summary>
    public double ChainWidth { get; init; } = 340;
    /// <summary>The user closed the mixer's "other apps cannot hear yap yet" notice.</summary>
    public bool CableHintDismissed { get; init; }
    /// <summary>
    /// The output yap used before it was sent to a virtual cable, so it can go
    /// back there: an endpoint id, "" for Windows default, null when unknown.
    /// </summary>
    public string? OutputBeforeCable { get; init; }

    public static string FilePath => Path.Combine(
        Environment.GetEnvironmentVariable("APPDATA") ?? Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "MicChain", "ui.json");

    public static UiPreferences Load()
    {
        try
        {
            var value = JsonSerializer.Deserialize(File.ReadAllText(FilePath), UiJsonContext.Default.UiPreferences) ?? new();
            return value with
            {
                Scale = value.Scale is 0 or 125 or 150 ? value.Scale : 0,
                Theme = value.Theme is "Dark" or "Light" or "System" ? value.Theme : "Dark",
                Background = value.Background is "Solid" or "Mica" or "Mica Alt" or "Acrylic" or "Gradient" ? value.Background : "Solid",
                Tint = TryNormalizeTint(value.Tint, out var tint) ? tint : "#A6FF00",
                TintStrength = Math.Clamp(value.TintStrength, 0, 100),
                Density = value.Density is "Compact" or "Comfortable" ? value.Density : "Compact",
                Editor = value.Editor is "Inline" or "Pop out" ? value.Editor : "Inline",
                Width = Math.Clamp(value.Width, 360, 2400),
                Height = Math.Clamp(value.Height, 320, 1600),
                ChainWidth = Math.Clamp(value.ChainWidth is 0 ? 340 : value.ChainWidth, 240, 1600)
            };
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException) { return new(); }
    }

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
