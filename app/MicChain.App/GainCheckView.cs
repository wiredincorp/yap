using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// "Talk for 5 seconds" (roadmap F2): asks the engine to measure the input level while
/// the user talks, then shows <see cref="GainHint"/>'s suggestion. It never changes a
/// level; the user applies the suggestion on the interface, in Windows, or with a Gain
/// effect. Used in the footer input meter's flyout and the setup guide's mic step.
/// </summary>
public sealed class GainCheckView : UserControl
{
    private static readonly TimeSpan PollInterval = TimeSpan.FromMilliseconds(200);

    private readonly Button _start = new() { Content = $"Talk for {GainHint.CheckSeconds} seconds", Style = TextStyles.Get("AccentButtonStyle") };
    private readonly ProgressBar _progress = new() { Maximum = 1, Visibility = Visibility.Collapsed, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock _note = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly TextBlock _title = TextStyles.Text("", TextStyles.BodyStrong, wrap: true);
    private readonly TextBlock _detail = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly HyperlinkButton _soundSettings = new() { Content = "Open Windows sound settings", Padding = new(0) };
    private CancellationTokenSource? _run;
    private bool _available = true;

    /// <summary>
    /// Asks the engine: start a check (true) or say how it is going (false). Returns null
    /// when the engine can't measure levels.
    /// </summary>
    public Func<bool, CancellationToken, Task<LevelReading?>>? Check { get; set; }

    /// <param name="automationPrefix">Prefix for stable UI Automation IDs.</param>
    public GainCheckView(string automationPrefix)
    {
        AutomationProperties.SetAutomationId(_start, $"{automationPrefix}GainCheck");
        AutomationProperties.SetName(_start, $"Talk for {GainHint.CheckSeconds} seconds to check your level");
        AutomationProperties.SetAutomationId(_title, $"{automationPrefix}GainCheckResult");
        AutomationProperties.SetLiveSetting(_title, AutomationLiveSetting.Polite);
        AutomationProperties.SetAutomationId(_detail, $"{automationPrefix}GainCheckDetail");
        AutomationProperties.SetName(_progress, "Listening");
        _start.Click += async (_, _) => await RunAsync();
        _soundSettings.Click += async (_, _) =>
        {
            try { await Windows.System.Launcher.LaunchUriAsync(new Uri("ms-settings:sound")); }
            catch (Exception e) when (e is System.Runtime.InteropServices.COMException or InvalidOperationException) { }
        };

        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _start.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(_start);
        row.Children.Add(_progress); Grid.SetColumn(_progress, 1);

        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(_note);
        panel.Children.Add(row);
        panel.Children.Add(_title);
        panel.Children.Add(_detail);
        panel.Children.Add(_soundSettings);
        Content = panel;
        ShowIdle();
    }

    /// <summary>Whether a check can start now, and if not, why (shown under the button).</summary>
    public void SetAvailable(bool available, string? reason = null)
    {
        _available = available;
        var listening = _run is not null;
        _start.IsEnabled = available && !listening;
        if (!listening) { _note.Text = available ? Intro : reason ?? Intro; }
    }

    private static string Intro =>
        $"Talk the way you normally do for {GainHint.CheckSeconds} seconds. yap measures your level before any effect and suggests a gain. "
        + "It doesn't change anything itself.";

    private void ShowIdle()
    {
        _note.Text = Intro;
        _title.Visibility = _detail.Visibility = _soundSettings.Visibility = Visibility.Collapsed;
    }

    private void ShowListening(float progress)
    {
        _start.Content = GainHint.Listening(progress);
        _progress.Value = Math.Clamp(progress, 0, 1);
        _progress.Visibility = Visibility.Visible;
    }

    private void Show(GainHint.Suggestion suggestion)
    {
        _title.Text = suggestion.Title;
        _detail.Text = suggestion.Detail;
        _title.Visibility = _detail.Visibility = Visibility.Visible;
        _soundSettings.Visibility = suggestion.OffersSoundSettings ? Visibility.Visible : Visibility.Collapsed;
    }

    private void Fail(string title, string detail) =>
        Show(new(GainHint.Verdict.Failed, 0, title, detail, false));

    private async Task RunAsync()
    {
        if (Check is not { } check || _run is not null) { return; }
        using var run = _run = new CancellationTokenSource();
        var token = run.Token;
        _start.IsEnabled = false;
        _title.Visibility = _detail.Visibility = _soundSettings.Visibility = Visibility.Collapsed;
        ShowListening(0);
        try
        {
            var reading = await check(true, token);
            // The engine finishes on its own after the span; this only guards against a
            // check that never reports back.
            var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(GainHint.CheckSeconds + 5);
            while (reading is { Measuring: true } && DateTime.UtcNow < deadline)
            {
                ShowListening(reading.Progress);
                await Task.Delay(PollInterval, token);
                reading = await check(false, token);
            }
            if (reading is null) { Fail("This engine can't measure your level", "Restart yap to update its audio engine, then try again."); }
            else if (reading.Measuring) { Fail("The check didn't finish", "yap stopped hearing the mic. Check that audio is running, then try again."); }
            else { Show(GainHint.Suggest(reading)); }
        }
        catch (OperationCanceledException) { }
        catch (EngineException e) { Fail("The check didn't start", e.Message); }
        catch (Exception e) when (e is IOException or ObjectDisposedException or TimeoutException) { Fail("The check didn't finish", "yap lost its audio engine. Try again once it reconnects."); }
        finally
        {
            _run = null;
            _start.Content = $"Talk for {GainHint.CheckSeconds} seconds";
            _progress.Visibility = Visibility.Collapsed;
            _start.IsEnabled = _available;
        }
    }
}
