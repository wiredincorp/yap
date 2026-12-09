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
/// State colours for the footer's transport toggles: each a soft fill and a
/// coloured glyph of its own hue while on, the plain button while off. They
/// are theme dictionaries on the button, so they follow dark, light and high
/// contrast (system highlight colours) without code on every theme change.
/// </summary>
internal static class TransportColors
{
    /// <summary>Audio running: the app's accent.</summary>
    public static ResourceDictionary Live() => Make("A6FF00", "3F7300");
    /// <summary>Output muted: a warm red.</summary>
    public static ResourceDictionary Muted() => Make("FF7B72", "C42B1C");
    /// <summary>Monitor on: a cool blue, apart from both.</summary>
    public static ResourceDictionary Monitor() => Make("7CC4FF", "0F6CBD");

    private static ResourceDictionary Make(string dark, string light) =>
        (ResourceDictionary)XamlReader.Load($$"""
            <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                                xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
             <ResourceDictionary.ThemeDictionaries>
              <ResourceDictionary x:Key="Default">{{Brushes(dark, "2E", "40", "22", "59")}}</ResourceDictionary>
              <ResourceDictionary x:Key="Light">{{Brushes(light, "1F", "2E", "17", "4D")}}</ResourceDictionary>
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

    /// <summary>Fill alphas for rest, hover and press; the border is the hue at its own alpha.</summary>
    private static string Brushes(string hue, string rest, string hover, string pressed, string border) => $"""
        <SolidColorBrush x:Key="ToggleButtonBackgroundChecked" Color="#{rest}{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPointerOver" Color="#{hover}{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonBackgroundCheckedPressed" Color="#{pressed}{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonForegroundChecked" Color="#FF{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPointerOver" Color="#FF{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonForegroundCheckedPressed" Color="#FF{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonBorderBrushChecked" Color="#{border}{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPointerOver" Color="#{border}{hue}"/>
        <SolidColorBrush x:Key="ToggleButtonBorderBrushCheckedPressed" Color="#{border}{hue}"/>
        """;
}
