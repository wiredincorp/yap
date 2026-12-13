using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Direct destinations in Ctrl+1 to Ctrl+5 order. AppAudio and Channels share the Mixer tab.</summary>
public enum MixerPage { Effects, Soundboard, AppAudio, Headphones, Channels }

/// <summary>What the soundboard and app audio pages need from the window.</summary>
internal interface IMixerHost
{
    /// <summary>The engine, or null while it is not connected.</summary>
    EngineConnection? Engine { get; }
    CancellationToken Lifetime { get; }
    nint WindowHandle { get; }
    /// <summary>A short message in the title bar.</summary>
    void ShowMessage(string text);
}

internal static class MixerPages
{
    public static string Title(MixerPage page) => page switch
    {
        MixerPage.Soundboard => "Soundboard",
        MixerPage.AppAudio => "Choose apps to share",
        MixerPage.Headphones => "Headphones",
        MixerPage.Channels => "Mixer",
        _ => "Mic",
    };

    public static string Glyph(MixerPage page) => page switch
    {
        MixerPage.Soundboard => "",
        MixerPage.AppAudio => "",
        MixerPage.Headphones => "\uE7F6",
        MixerPage.Channels => "\uE9E9",
        _ => "\uE720",
    };

    public static string Description(MixerPage page) => page switch
    {
        MixerPage.Soundboard => "Play sounds into your mic",
        MixerPage.AppAudio => "Send apps' sound into your mic",
        MixerPage.Headphones => "Effects on what you hear",
        MixerPage.Channels => "Share apps (Ctrl+3) and adjust what others hear",
        _ => "Effects on your voice",
    };

    /// <summary>An icon and a label for a header button.</summary>
    public static StackPanel Label(string glyph, string text) => new()
    {
        Orientation = Orientation.Horizontal, Spacing = 8,
        Children = { new FontIcon { Glyph = glyph, FontSize = 14 }, new TextBlock { Text = text, VerticalAlignment = VerticalAlignment.Center } },
    };

    /// <summary>The empty state of a page: a glyph, a line, a note and an action.</summary>
    public static StackPanel Empty(string glyph, string title, string note, FrameworkElement? action = null)
    {
        var panel = new StackPanel { Spacing = 8, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center, MaxWidth = 360, Padding = new(16) };
        panel.Children.Add(new FontIcon { Glyph = glyph, FontSize = 32, Style = TextStyles.Get("EffectIconStyle"), Margin = new(0, 0, 0, 8) });
        var heading = TextStyles.Text(title, TextStyles.BodyStrong, wrap: true);
        heading.TextAlignment = TextAlignment.Center;
        panel.Children.Add(heading);
        var body = TextStyles.Text(note, TextStyles.SecondaryCaption, wrap: true);
        body.TextAlignment = TextAlignment.Center;
        panel.Children.Add(body);
        if (action is not null) { action.HorizontalAlignment = HorizontalAlignment.Center; action.Margin = new(0, 8, 0, 0); panel.Children.Add(action); }
        return panel;
    }
}
