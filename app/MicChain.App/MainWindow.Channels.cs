using MicChain.EngineClient;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

// Input channels: which inputs of the device are the microphone. A mic on input 1 of a
// two-input interface is otherwise heard in the left ear only. Offered in the microphone menu,
// on Settings › Audio and on the Routing page, which share one list of choices.
public sealed partial class MainWindow
{
    private IReadOnlyList<InputChannelChoice>? _inputChannelChoices;

    /// <summary>Engines with "audio.inputChannels.v1" take mono, mixed or stereo input.</summary>
    private static bool SupportsInputChannels(EngineConnection? engine) =>
        engine?.Info.Capabilities?.Contains("audio.inputChannels.v1") == true;

    /// <summary>The input's channel count; an unknown one is taken as two, the common case.</summary>
    private int InputChannelCount() => InputChannelChoices.Channels(_state, _devices.Devices) ?? 2;

    /// <summary>Adds the "Input channels" submenu, for the output menu when the microphone pill is hidden.</summary>
    private void AddInputChannelItems(List<MenuFlyoutItemBase> items)
    {
        if (!SupportsInputChannels(_engine) || _state is not { } state) { return; }
        if (InputChannelCount() < 2)
        {
            var single = new MenuFlyoutItem { Text = "Input channels: one, in both ears", IsEnabled = false };
            ToolTipService.SetToolTip(single, "This input has a single channel, so it is already heard on both sides.");
            items.Add(single);
            return;
        }
        var sub = new MenuFlyoutSubItem { Text = "Input channels", Icon = new FontIcon { Glyph = "" } };
        ToolTipService.SetToolTip(sub, "Which inputs are your microphone. Mono puts one input in both ears.");
        var choices = InputChannelChoices.For(InputChannelCount(), state.Settings);
        var current = InputChannelChoices.IndexOf(choices, state.Settings);
        for (var i = 0; i < choices.Count; i++)
        {
            var choice = choices[i];
            var item = new RadioMenuFlyoutItem
            {
                Text = choice.Label,
                GroupName = "InputChannels",
                IsChecked = i == current,
                IsEnabled = !_busy,
            };
            item.Click += async (_, _) => await ApplyInputChannelsAsync(choice);
            sub.Items.Add(item);
        }
        items.Add(sub);
    }

    private async Task ApplyInputChannelsAsync(InputChannelChoice choice)
    {
        if (_state is not { } state || InputChannelChoices.IndexOf((InputChannelChoice[])[choice], state.Settings) == 0) { return; }
        await RunCommandAsync(async engine =>
            ShowState(await engine.ConfigureAudioAsync(InputChannelChoices.Configuration(state.Settings, choice), _lifetime.Token), true));
    }

    /// <summary>Fills the Settings › Audio and Routing choices from the engine's state.</summary>
    private void ShowInputChannels(AudioSettings settings)
    {
        var count = InputChannelCount();
        var choices = InputChannelChoices.For(count, settings);
        if (_inputChannelChoices is null || !choices.Select(c => c.Label).SequenceEqual(_inputChannelChoices.Select(c => c.Label)))
        {
            _inputChannelChoices = choices;
            InputChannelsChoice.ItemsSource = choices;
            RoutingChannel.ItemsSource = choices;
        }
        var index = InputChannelChoices.IndexOf(choices, settings);
        if (InputChannelsChoice.SelectedIndex != index) { InputChannelsChoice.SelectedIndex = index; }
        var single = count < 2;
        InputChannelsChoice.IsEnabled = !single;
        RoutingChannel.IsEnabled = !single;
        var tip = single ? "This input has a single channel, so it is already heard on both sides."
            : "Which inputs are your microphone. Mono puts one input in both ears.";
        ToolTipService.SetToolTip(InputChannelsChoice, tip);
        ToolTipService.SetToolTip(RoutingChannel, tip);
    }

    /// <summary>The input channel part of <see cref="Configuration"/>; the mode only for engines that have it.</summary>
    private (int? CaptureChannel, InputChannels? Mode) SelectedInputChannels()
    {
        var saved = _state?.Settings.CaptureChannel;
        if (InputChannelsChoice.SelectedItem is not InputChannelChoice choice) { return (saved, null); }
        if (!SupportsInputChannels(_engine)) { return (choice.Mode == InputChannels.Mono ? choice.Channel : null, null); }
        var (channel, mode) = InputChannelChoices.Selection(choice, saved);
        return (channel, mode);
    }
}
