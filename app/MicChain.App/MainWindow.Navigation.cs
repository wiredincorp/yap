using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

public sealed partial class MainWindow
{
    private readonly Dictionary<MixerPage, RadioButton> _lastTab = [];
    private bool _switching;
    private int _navigationMode = -1;

    private void SetUpNavigation()
    {
        SearchCommands.Click += (_, _) => TogglePalette();
        Bind(SectionEffects, MixerPage.Effects);
        Bind(SectionHeadphones, MixerPage.Headphones);
        Bind(SectionSoundboard, MixerPage.Soundboard);
        Bind(SectionMixer, MixerPage.Channels);

        void Bind(RadioButton button, MixerPage page)
        {
            AutomationProperties.SetName(button, MixerPages.Title(page));
            ToolTipService.SetToolTip(button, $"{MixerPages.Description(page)} · Ctrl+{(int)page + 1}");
            button.Checked += (_, _) => { if (!_switching) { ShowPage(page); } };
        }
    }

    private void ArrangeNavigation(double width)
    {
        // One set of peers and focus targets, even across a live resize.
        var mode = width < 250 ? 0 : width < 340 ? 1 : width < 400 ? 2 : width < 780 ? 3 : 4;
        if (_navigationMode == mode) { return; }
        _navigationMode = mode;
        var inline = mode == 4;
        Grid.SetRow(SectionTabs, inline ? 0 : 1);
        Grid.SetColumn(SectionTabs, inline ? 1 : 0);
        Grid.SetColumnSpan(SectionTabs, inline ? 1 : 5);
        SectionTabs.Margin = inline ? new(12, 0, 8, 0) : new(0, 0, 0, 8);
        var padding = mode switch { 0 => 3, 1 => 4, 2 => 9, _ => 14 };
        foreach (RadioButton tab in SectionTabs.Children)
        {
            tab.FontSize = mode switch { 0 => 11, 1 => 12, 2 => 13, _ => 14 };
            tab.Padding = new(padding, 0, padding, 0);
        }
        QueueTitleBarRegions();
    }

    private int _captionMode = -1;

    private void ArrangeCompactCaptions(double width)
    {
        var mode = width < 340 ? 0 : width < 500 ? 1 : 2;
        if (mode == _captionMode) { return; }
        _captionMode = mode;
        Wordmark.Visibility = mode == 0 ? Visibility.Collapsed : Visibility.Visible;
        UpdateLabel.Visibility = mode < 2 ? Visibility.Collapsed : Visibility.Visible;
        void Tab(SelectorBarItem tab, string title, string glyph)
        {
            if (string.IsNullOrEmpty(AutomationProperties.GetName(tab))) { AutomationProperties.SetName(tab, title); }
            ToolTipService.SetToolTip(tab, title);
            tab.Text = mode == 0 ? string.Empty : title;
            tab.Icon = mode == 0 ? new FontIcon { Glyph = glyph, FontSize = 16 } : null;
        }
        Tab(AppearanceTab, "Appearance", "\uE790");
        Tab(AudioTab, "Audio", "\uE767");
        Tab(HotkeysTab, "Hotkeys", "\uE765");
        Tab(PluginsTab, "Plugins", "\uE74C");
        Tab(AboutButton, "About", "\uE946");
    }

    private bool HasLocalTabs => _page is MixerPage.Effects or MixerPage.Headphones
        || (_page == MixerPage.Channels && _channelsView?.ShownEditor is not null);

    private void RestoreSection(MixerPage page)
    {
        _switching = true;
        try
        {
            if (HasLocalTabs)
            {
                _lastTab[_page] = EditorTab.IsChecked == true ? EditorTab
                    : RoutingTab.IsChecked == true ? RoutingTab : EffectsTab;
            }
            _page = page;
            var section = page switch
            {
                MixerPage.Effects => SectionEffects,
                MixerPage.Headphones => SectionHeadphones,
                MixerPage.Soundboard => SectionSoundboard,
                _ => SectionMixer,
            };
            section.IsChecked = true;
            var target = HasLocalTabs ? _lastTab.GetValueOrDefault(page, EffectsTab) : EffectsTab;
            target.IsChecked = true;
        }
        finally { _switching = false; }
    }
}
