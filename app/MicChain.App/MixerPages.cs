using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>What the mixer shows: the effect chain, the soundboard, app audio, what you hear or the channels.</summary>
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
        MixerPage.AppAudio => "App audio",
        MixerPage.Headphones => "What you hear",
        MixerPage.Channels => "Channels",
        // Named for what it changes, beside What you hear: the two effect chains.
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

    private static string Description(MixerPage page) => page switch
    {
        MixerPage.Soundboard => "Play sounds into your mic",
        MixerPage.AppAudio => "Send apps' sound into your mic",
        MixerPage.Headphones => "Effects on what you hear",
        MixerPage.Channels => "A level, mute, meter and effects for each sound in your mic",
        _ => "Effects on your voice",
    };

    /// <summary>
    /// A page's heading: its name with a chevron, opening a menu of the
    /// mixer pages. It sits where each page's title would.
    /// </summary>
    public static Button Switcher(MixerPage page, Action<MixerPage> choose)
    {
        var title = TextStyles.Text(Title(page), TextStyles.Subtitle);
        title.VerticalAlignment = VerticalAlignment.Center;
        // The page's icon in the accent colour says at a glance which chain is
        // being edited (Mic or Headphones), even before the title is read.
        var icon = new FontIcon { Glyph = Glyph(page), FontSize = 18, VerticalAlignment = VerticalAlignment.Center, Margin = new(0, 2, 0, 0), Style = TextStyles.Get("EffectIconStyle") };
        var chevron = new FontIcon { Glyph = "", FontSize = 12, VerticalAlignment = VerticalAlignment.Center, Margin = new(0, 4, 0, 0), Style = TextStyles.Get("TertiaryIconStyle") };
        var button = new Button
        {
            Style = TextStyles.Get("QuietButtonStyle"),
            Padding = new(8, 2, 8, 4),
            // The text lines up with the content under it; the hover fill reaches past it.
            Margin = new(-8, 0, 0, 0),
            VerticalAlignment = VerticalAlignment.Center,
            Content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children = { icon, title, chevron } },
        };
        AutomationProperties.SetName(button, $"{Title(page)}. Switch page");
        AutomationProperties.SetAutomationId(button, "MixerPageSwitcher");
        ToolTipService.SetToolTip(button, "Switch mixer page");
        var menu = new MenuFlyout { Placement = Microsoft.UI.Xaml.Controls.Primitives.FlyoutPlacementMode.BottomEdgeAlignedLeft };
        foreach (var each in Enum.GetValues<MixerPage>())
        {
            var item = new RadioMenuFlyoutItem
            {
                Text = Title(each), GroupName = "MixerPage", IsChecked = each == page,
                Icon = new FontIcon { Glyph = Glyph(each) },
                KeyboardAcceleratorTextOverride = $"Ctrl+{(int)each + 1}",
            };
            ToolTipService.SetToolTip(item, Description(each));
            item.Click += (_, _) => choose(each);
            menu.Items.Add(item);
        }
        button.Flyout = menu;
        return button;
    }

    /// <summary>A page's header row: the switcher, then any controls, right-aligned.</summary>
    public static Grid Header(Button switcher, params FrameworkElement[] actions)
    {
        var header = new Grid { ColumnSpacing = 8, MinHeight = 40 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.Children.Add(switcher);
        var column = 2;
        foreach (var action in actions)
        {
            header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            action.VerticalAlignment = VerticalAlignment.Center;
            Grid.SetColumn(action, column++);
            header.Children.Add(action);
        }
        return header;
    }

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
