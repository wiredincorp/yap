using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// The Windows 11 type ramp for views built in code. Keys are the built-in
/// WinUI styles plus yap's secondary/tertiary variants in App.xaml, so code
/// and XAML text look the same and follow the theme.
/// </summary>
internal static class TextStyles
{
    public const string Caption = "CaptionTextBlockStyle";
    public const string SecondaryCaption = "SecondaryCaptionTextStyle";
    public const string TertiaryCaption = "TertiaryCaptionTextStyle";
    public const string Body = "BodyTextBlockStyle";
    public const string SecondaryBody = "SecondaryBodyTextStyle";
    public const string BodyStrong = "BodyStrongTextBlockStyle";
    public const string Subtitle = "SubtitleTextBlockStyle";

    public static Style Get(string key) => (Style)Application.Current.Resources[key];

    /// <summary>A text block in the given style; single-line text trims instead of wrapping.</summary>
    public static TextBlock Text(string text, string style, bool wrap = false) => new()
    {
        Text = text, Style = Get(style),
        TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap,
        TextTrimming = wrap ? TextTrimming.None : TextTrimming.CharacterEllipsis,
    };

    /// <summary>A translucent card using the same theme resources as XAML views.</summary>
    public static Border Card(UIElement? child = null) => new() { Style = Get("CardStyle"), Child = child };
}
