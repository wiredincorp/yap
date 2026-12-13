using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

public sealed partial class MainWindow
{
    private readonly TextBlock _micSource = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly TextBlock _micSound = TextStyles.Text("", TextStyles.Subtitle, wrap: true);
    private readonly TextBlock _micState = TextStyles.Text("", TextStyles.BodyStrong, wrap: true);
    private readonly TextBlock _micDestination = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly Button _setupShortcut = new();
    private readonly Button _micOverviewButton = new();
    private readonly SoundCheckPanel _micPreview = new();

    private void SetUpOverview()
    {
        _micOverviewButton.Content = "Mic overview";
        AutomationProperties.SetAutomationId(_micOverviewButton, "MicOverview");
        EffectsEditor.SetOverviewButton(_micOverviewButton);

        var panel = new StackPanel { Spacing = 16, MaxWidth = 540, VerticalAlignment = VerticalAlignment.Center };
        panel.Children.Add(_micSound);
        panel.Children.Add(_micSource);
        var status = new StackPanel { Spacing = 6 };
        status.Children.Add(_micState);
        status.Children.Add(_micDestination);
        var tools = new FlowPanel();
        var levels = new Button { Content = "Check my level" };
        levels.Click += (_, _) => OpenGainCheck();
        tools.Children.Add(levels);
        _setupShortcut.Click += (_, _) => ShowSetupGuide();
        tools.Children.Add(_setupShortcut);
        status.Children.Add(tools);
        panel.Children.Add(TextStyles.Card(status));
        panel.Children.Add(TextStyles.Text("Starting sounds", TextStyles.BodyStrong));
        var choices = new FlowPanel();
        foreach (var starter in StarterPresets.All.Where(s => s.Name is "Clean voice" or "Noisy room" or "Game chat"))
        {
            var button = new Button { Content = starter.Name };
            ToolTipService.SetToolTip(button, starter.Description);
            button.Click += async (_, _) => await LoadStarterAsync(starter);
            choices.Children.Add(button);
        }
        panel.Children.Add(choices);
        panel.Children.Add(TextStyles.Text("Choosing a sound replaces the mic effects. Save your own preset first to keep changes.", TextStyles.SecondaryCaption, wrap: true));
        _micPreview.Engine = () => _engine;
        panel.Children.Add(_micPreview);
        EffectsEditor.Overview = new ScrollViewer
        {
            Content = panel, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Center,
        };
        _micPreview.StartRequested = SettingsSoundCheck.StartRequested = StartPreviewAsync;
        EffectsEditor.ShowOverview();
    }

    // Starting a preview never arms a speaker route. Leave a stopped mic
    // stopped until the user explicitly starts it in the setup guide.
    private Task StartPreviewAsync()
    {
        ShowSetupGuide();
        _guide.Go(OnboardingFlow.Microphone);
        return Task.CompletedTask;
    }

    private void UpdateOverview()
    {
        var live = _state?.Status == AudioStatus.Running;
        var chain = _state?.Settings.Chain;
        var count = chain?.Effects.Count ?? 0;
        _micSound.Text = _activePreset?.Name ?? (count > 0 ? "Custom sound" : "Your microphone");
        _micSource.Text = _state?.Streams?.Capture.DeviceName ?? (CaptureDevice.SelectedItem as DeviceChoice)?.Name ?? "Choose your microphone";
        _micState.Text = _engine is null ? "Reconnect to check your mic"
            : _state?.Status == AudioStatus.Recovering ? "Reconnecting audio…"
            : !live ? "Audio stopped"
            : _state?.Settings.Muted == true ? "Output muted · Others can’t hear you"
            : chain?.Bypassed == true ? "Effects bypassed"
            : count == 0 ? "Mic on · No effects" : $"Mic on · {chain!.Effects.Count(e => e.Enabled)} effects enabled";
        _micDestination.Text = CableCard.Status is { Working: true, Cable: { } cable }
            ? $"In Discord or OBS select {cable.Recording.Name}."
            : "Connect a virtual microphone to use yap in Discord, OBS or games.";
        _setupShortcut.Content = _preferences.SetupStep is not null ? "Resume setup" : "Setup guide";
        _micPreview.SetAudio(_engine is not null && live);
    }
}
