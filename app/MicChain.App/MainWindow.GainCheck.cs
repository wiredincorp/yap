using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace MicChain.App;

/// <summary>
/// The input meter's target band and "talk for 5 seconds" (roadmap F2). Clicking the
/// footer's input meter, or Ctrl+K "Check your mic level", opens the check; the setup
/// guide's mic step has its own. Both only suggest a gain; nothing here changes a level.
/// </summary>
public sealed partial class MainWindow
{
    private readonly GainCheckView _gainCheck = new("Footer");
    private readonly GainCheckView _guideGainCheck = new("Setup");
    private readonly Flyout _gainCheckFlyout = new() { Placement = FlyoutPlacementMode.TopEdgeAlignedLeft };

    private void SetUpGainCheck()
    {
        _input.ShowsTarget = true;
        _input.TargetHelp = $"{GainHint.BandHelp} Click the meter to check your level.";
        _guideMeter.ShowsTarget = true;
        _gainCheck.Check = _guideGainCheck.Check = CheckLevelAsync;

        var body = new StackPanel { Spacing = 8, Width = 340 };
        body.Children.Add(TextStyles.Text("Check your mic level", TextStyles.BodyStrong));
        body.Children.Add(_gainCheck);
        _gainCheckFlyout.Content = body;
        _gainCheckFlyout.Opening += (_, _) => UpdateGainCheck();

        // The meter opens it by mouse, touch and keyboard.
        InputMeterHost.IsTabStop = true;
        InputMeterHost.UseSystemFocusVisuals = true;
        AutomationProperties.SetName(InputMeterHost, "Input level. Press Enter to check your mic level.");
        AutomationProperties.SetAutomationId(InputMeterHost, "InputMeterButton");
        InputMeterHost.Tapped += (_, e) => { OpenGainCheck(); e.Handled = true; };
        InputMeterHost.KeyDown += (_, e) =>
        {
            if (e.Key is not (Windows.System.VirtualKey.Enter or Windows.System.VirtualKey.Space)) { return; }
            OpenGainCheck();
            e.Handled = true;
        };
    }

    private void OpenGainCheck()
    {
        if (_closed) { return; }
        // The footer can hide its meters; the flyout then opens over the footer.
        FrameworkElement target = InputMeterHost.ActualWidth > 0 && InputMeterHost.Visibility == Visibility.Visible ? InputMeterHost : Footer;
        _gainCheckFlyout.ShowAt(target);
    }

    /// <summary>Whether a check can run now; called wherever the engine or audio state changes.</summary>
    private void UpdateGainCheck()
    {
        var (available, reason) = GainCheckAvailability();
        _gainCheck.SetAvailable(available, reason);
        _guideGainCheck.SetAvailable(available, reason);
    }

    private (bool Available, string? Reason) GainCheckAvailability() =>
        _engine is null ? (false, "The level check needs the audio engine.")
        : _engine.Info.Capabilities?.Contains(GainHint.Capability) != true ? (false, "Restart yap to update its audio engine, then check your level.")
        : _state?.Status != AudioStatus.Running ? (false, "Start audio first: the check listens to your mic while yap runs.")
        : (true, null);

    private async Task<LevelReading?> CheckLevelAsync(bool start, CancellationToken token)
    {
        if (_engine is not { } engine || engine.Info.Capabilities?.Contains(GainHint.Capability) != true) { return null; }
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, _lifetime.Token);
        return await engine.CheckLevelAsync(start, linked.Token);
    }
}
