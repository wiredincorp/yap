using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Markup;

namespace MicChain.App;

/// <summary>
/// A footer toggle whose checked state the app sets. A click, the keyboard,
/// an access key and UI Automation's Toggle (what screen readers use, which
/// raises no Click) all arrive as <see cref="ToggleRequested"/>, so each way
/// in runs the same command. The play/stop button keeps its state until the
/// engine reports one; it never shows "running" before audio runs.
/// </summary>
public sealed partial class TransportToggle : ToggleButton
{
    public event EventHandler? ToggleRequested;
    protected override void OnToggle() => ToggleRequested?.Invoke(this, EventArgs.Empty);
}

/// <summary>
/// State colours for the footer's transport toggles: while on, each is a
/// solid fill of its own hue with a contrasting glyph and no outline; while
/// off, the plain button. They are theme dictionaries on the button, so they
/// follow dark, light and high contrast (system highlight colours) without
/// code on every theme change.
/// </summary>
internal static class TransportColors
{
    /// <summary>Audio running: the app's accent.</summary>
    public static ResourceDictionary Live() => Make(0xA6FF00, 0x3F7300);
    /// <summary>Output muted: a warm red.</summary>
    public static ResourceDictionary Muted() => Make(0xFF7B72, 0xC42B1C);
    /// <summary>Monitor on: a cool blue, apart from both.</summary>
    public static ResourceDictionary Monitor() => Make(0x7CC4FF, 0x0F6CBD);

    private static ResourceDictionary Make(int dark, int light) =>
        (ResourceDictionary)XamlReader.Load($$"""
            <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                                xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
             <ResourceDictionary.ThemeDictionaries>
              <ResourceDictionary x:Key="Default">{{Brushes(dark, glyph: 0x101210, hover: Mix(dark, 0xFFFFFF, 0.18), pressed: Mix(dark, 0x000000, 0.16))}}</ResourceDictionary>
              <ResourceDictionary x:Key="Light">{{Brushes(light, glyph: 0xFFFFFF, hover: Mix(light, 0xFFFFFF, 0.14), pressed: Mix(light, 0x000000, 0.18))}}</ResourceDictionary>
              <ResourceDictionary x:Key="HighContrast">
               <SolidColorBrush x:Key="ToggleButtonBackgroundChecked" Color="{ThemeResource SystemColorHighlightColor}"/>
               <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPointerOver" Color="{ThemeResource SystemColorHighlightColor}"/>
               <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPressed" Color="{ThemeResource SystemColorHighlightColor}"/>
               <SolidColorBrush x:Key="ToggleButtonForegroundChecked" Color="{ThemeResource SystemColorHighlightTextColor}"/>
               <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
               <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPressed" Color="{ThemeResource SystemColorHighlightTextColor}"/>
               <SolidColorBrush x:Key="ToggleButtonBorderBrushChecked" Color="{ThemeResource SystemColorHighlightTextColor}"/>
               <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
               <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPressed" Color="{ThemeResource SystemColorHighlightTextColor}"/>
              </ResourceDictionary>
             </ResourceDictionary.ThemeDictionaries>
            </ResourceDictionary>
            """);

    /// <summary>Opaque fills for rest, hover and press, a glyph that reads on them, and no outline.</summary>
    private static string Brushes(int fill, int glyph, int hover, int pressed) => $"""
        <SolidColorBrush x:Key="ToggleButtonBackgroundChecked" Color="{Hex(fill)}"/>
        <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPointerOver" Color="{Hex(hover)}"/>
        <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPressed" Color="{Hex(pressed)}"/>
        <SolidColorBrush x:Key="ToggleButtonForegroundChecked" Color="{Hex(glyph)}"/>
        <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPointerOver" Color="{Hex(glyph)}"/>
        <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPressed" Color="{Hex(glyph)}"/>
        <SolidColorBrush x:Key="ToggleButtonBorderBrushChecked" Color="Transparent"/>
        <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPointerOver" Color="Transparent"/>
        <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPressed" Color="Transparent"/>
        """;

    private static string Hex(int rgb) => $"#FF{rgb & 0xFFFFFF:X6}";

    /// <summary>Moves a colour toward another by <paramref name="amount"/> (0–1).</summary>
    internal static int Mix(int from, int to, double amount)
    {
        int Channel(int shift)
        {
            var a = (from >> shift) & 0xFF;
            var b = (to >> shift) & 0xFF;
            return (int)Math.Round(a + (b - a) * amount) << shift;
        }
        return Channel(16) | Channel(8) | Channel(0);
    }
}
