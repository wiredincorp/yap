using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>
/// Guided setup for using yap in other apps through a virtual cable: finds an
/// installed cable, sets it up in one step, keeps checking it, and names the
/// microphone to choose in the other app.
/// </summary>
public sealed class CableSetupCard : UserControl
{
    private const string SteamDriverInstall = "steam://installaudiocapturedriver";
    private readonly Border _statusBadge = new()
    {
        CornerRadius = new(10),
        Padding = new(8, 2, 8, 2),
        VerticalAlignment = VerticalAlignment.Center,
    };
    private readonly TextBlock _statusBadgeText = TextStyles.Text("", TextStyles.Caption);
    private readonly TextBlock _summary = TextStyles.Text("Looking for a virtual cable…", TextStyles.SecondaryBody, wrap: true);
    private readonly StackPanel _others = new() { Spacing = 8, Visibility = Visibility.Collapsed };
    private readonly StackPanel _otherRows = new() { Spacing = 8 };
    private readonly StackPanel _checks = new() { Spacing = 6, Visibility = Visibility.Collapsed };
    private readonly Expander _checksExpander = new()
    {
        HorizontalAlignment = HorizontalAlignment.Stretch,
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        IsExpanded = false,
        Visibility = Visibility.Collapsed,
    };
    private readonly StackPanel _passedChecks = new() { Spacing = 6 };
    private readonly Button _primary = new() { Style = TextStyles.Get("AccentButtonStyle"), CornerRadius = new(8), BorderThickness = new(0), Visibility = Visibility.Collapsed };
    private readonly StackPanel _appMicrophone = new() { Spacing = 8, Visibility = Visibility.Collapsed };
    private readonly TextBlock _microphoneName = TextStyles.Text("", TextStyles.BodyStrong, wrap: true);
    private readonly TextBlock _result = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly HyperlinkButton _soundSettings = new() { Content = "Open Windows sound settings", Padding = new(0), Visibility = Visibility.Collapsed };
    private readonly Button _setupOptions = new() { Content = "Setup options", Style = TextStyles.Get("QuietButtonStyle"), CornerRadius = new(8), BorderThickness = new(0), Padding = new(10, 5, 10, 5), Visibility = Visibility.Collapsed };
    private readonly Border _rateHint = TextStyles.Card();
    private readonly TextBlock _rateSummary = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly StackPanel _rateDetails = new() { Spacing = 4, Margin = new(28, 2, 0, 0), Visibility = Visibility.Collapsed };
    private readonly Button _rateDetailsToggle = new() { Content = "Details", Style = TextStyles.Get("QuietButtonStyle"), CornerRadius = new(8), BorderThickness = new(0), Padding = new(10, 5, 10, 5) };
    private readonly TextBlock _rateChain = TextStyles.Text("", TextStyles.Caption, wrap: true);
    private readonly TextBlock _rateCost = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly TextBlock _rateAdvice = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Button _rateSwitch = new() { CornerRadius = new(8), BorderThickness = new(0), Visibility = Visibility.Collapsed };
    private string? _rateDetailsKey;
    private string? _renderDeviceId, _inputDeviceId, _audioProblem;
    private bool _running, _muted, _connected, _loaded, _lowLatency;
    private MicChain.EngineClient.PassthroughInfo? _streams;

    /// <summary>The rate hint the user hid (<see cref="RateHint.Key"/>); it shows again when the rates change.</summary>
    public string? DismissedRateHint { get; set; }
    /// <summary>The user hid the rate hint with this key.</summary>
    public event EventHandler<string>? RateHintDismissed;
    /// <summary>The rate hint shown now, or null.</summary>
    public RateHint? RateHint { get; private set; }
    private CableRouting? _routing;

    internal void BindRouting(CableRouting routing)
    {
        _routing = routing;
        routing.BusyChanged += Render;
    }

    /// <summary>Takes the user to yap's Input picker.</summary>
    public Action? ChooseInput { get; set; }

    /// <summary>Asks the engine whether yap's sound reaches the cable's recording side; null when it cannot check.</summary>
    public Func<CancellationToken, Task<MicChain.EngineClient.CableHearing?>>? CheckHearing { get; set; }

    private readonly Button _hearingButton = new() { Content = "Check virtual microphone", CornerRadius = new(8), BorderThickness = new(0), Visibility = Visibility.Collapsed };
    private readonly TextBlock _hearingText = TextStyles.Text("", TextStyles.Body, wrap: true);
    private readonly FontIcon _hearingIcon = new() { FontSize = 16, VerticalAlignment = VerticalAlignment.Top, Margin = new(0, 2, 0, 0) };
    private readonly Grid _hearingRow = new() { ColumnSpacing = 12, Visibility = Visibility.Collapsed };
    private CancellationTokenSource? _hearingRun;

    /// <summary>The cables Windows has, turned on or off; empty until the first look has finished.</summary>
    public IReadOnlyList<Cable> Cables => _routing?.Cables ?? [];
    /// <summary>A change to Windows or the engine is under way; another one would be ignored.</summary>
    public bool Busy => _routing?.Busy == true;

    /// <summary>The latest evaluation, or null until the first look at Windows has finished.</summary>
    public CableStatus? Status { get; private set; }
    public event EventHandler? StatusChanged;
    public bool SignalVerified { get; private set; }

    public CableSetupCard()
    {
        AutomationProperties.SetAutomationId(_summary, "CableSummary");
        AutomationProperties.SetAutomationId(_primary, "CablePrimary");
        AutomationProperties.SetAutomationId(_microphoneName, "CableMicrophone");
        AutomationProperties.SetAutomationId(_otherRows, "CableOthers");
        AutomationProperties.SetName(_hearingButton, "Check virtual microphone");
        ToolTipService.SetToolTip(_hearingButton, "Check the signal reaching this device. Select it in Discord or OBS separately.");
        AutomationProperties.SetName(_setupOptions, "Cable setup options");
        _statusBadge.Child = _statusBadgeText;
        ActualThemeChanged += (_, _) => { if (Status is { } status) { UpdateBadge(status); } };
        _result.Visibility = Visibility.Collapsed;
        _microphoneName.IsTextSelectionEnabled = true;

        var copy = new Button { Content = "Copy", CornerRadius = new(8), BorderThickness = new(0), Padding = new(10, 4, 10, 4), VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(copy, "Copy microphone name");
        copy.Click += (_, _) =>
        {
            var package = new Windows.ApplicationModel.DataTransfer.DataPackage();
            package.SetText(_microphoneName.Text);
            try { Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(package); ShowResult("Copied microphone name."); }
            catch (System.Runtime.InteropServices.COMException) { ShowResult("The clipboard is busy. Try again."); }
        };
        var microphoneRow = new Grid { ColumnSpacing = 10 };
        microphoneRow.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        microphoneRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var micText = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        micText.Children.Add(TextStyles.Text("Use in Discord, OBS & other apps", TextStyles.TertiaryCaption));
        micText.Children.Add(_microphoneName);
        microphoneRow.Children.Add(micText);
        microphoneRow.Children.Add(copy); Grid.SetColumn(copy, 1);
        var micPill = TextStyles.Card(microphoneRow);
        micPill.CornerRadius = new(8);
        micPill.Padding = new(12, 8, 10, 8);
        _appMicrophone.Children.Add(micPill);
        _hearingRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _hearingRow.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _hearingRow.Children.Add(_hearingIcon);
        _hearingRow.Children.Add(_hearingText); Grid.SetColumn(_hearingText, 1);
        AutomationProperties.SetAutomationId(_hearingText, "CableHearing");
        _hearingText.SetValue(AutomationProperties.LiveSettingProperty, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        _hearingButton.Click += async (_, _) => await CheckHearingAsync();
        _appMicrophone.Children.Add(_hearingRow);

        var again = new Button { Content = "Recheck", CornerRadius = new(8), BorderThickness = new(0) };
        AutomationProperties.SetName(again, "Check again");
        again.Click += async (_, _) => { ShowResult(string.Empty); await RefreshAsync(); };
        // Wraps rather than cutting off a button in a narrow window or the setup guide.
        var actions = new FlowPanel();
        actions.Children.Add(_primary);
        actions.Children.Add(_hearingButton);
        actions.Children.Add(again);
        actions.Children.Add(_setupOptions);

        BuildRateHint();
        _checksExpander.Content = _passedChecks;
        AutomationProperties.SetAutomationId(_checksExpander, "CablePassedChecks");
        _primary.Click += async (_, _) => await RunAsync(Status?.Primary ?? CableAction.None);
        _others.Children.Add(TextStyles.Text("Other cables", TextStyles.BodyStrong));
        _others.Children.Add(_otherRows);
        _soundSettings.Click += (_, _) => OpenLink("ms-settings:sound");
        _setupOptions.Click += async (_, _) => await ShowSetupOptionsAsync();

        var header = new Grid { ColumnSpacing = 8 };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        // The section above is titled "Virtual microphone", so the card opens with what it found.
        header.Children.Add(_summary);
        _statusBadge.VerticalAlignment = VerticalAlignment.Top;
        header.Children.Add(_statusBadge); Grid.SetColumn(_statusBadge, 1);

        var root = new StackPanel { Spacing = 12 };
        root.Children.Add(header);
        root.Children.Add(_checks);
        root.Children.Add(_rateHint);
        root.Children.Add(_appMicrophone);
        root.Children.Add(actions);
        root.Children.Add(_checksExpander);
        root.Children.Add(_others);
        root.Children.Add(_result);
        root.Children.Add(_soundSettings);
        Content = root;
    }

    /// <summary>What the engine is doing now. Called whenever its state or the device list changes.</summary>
    /// <param name="inputDeviceId">The microphone yap listens to, with Windows default resolved.</param>
    /// <param name="audioProblem">The engine's error while audio cannot run, such as an unplugged input.</param>
    /// <param name="streams">The engine's open streams, for the rate hint; null while stopped.</param>
    /// <param name="lowLatency">yap asks for the shortest buffers.</param>
    public void SetAudio(bool connected, string? renderDeviceId, bool running, bool muted, string? inputDeviceId = null, string? audioProblem = null,
        MicChain.EngineClient.PassthroughInfo? streams = null, bool lowLatency = false)
    {
        if (!connected || !running || muted || audioProblem is not null || renderDeviceId != _renderDeviceId || inputDeviceId != _inputDeviceId)
        {
            SignalVerified = false;
            _hearingRun?.Cancel();
            _hearingRow.Visibility = Visibility.Collapsed;
        }
        (_connected, _renderDeviceId, _running, _muted, _inputDeviceId, _audioProblem) = (connected, renderDeviceId, running, muted, inputDeviceId, audioProblem);
        (_streams, _lowLatency) = (streams, lowLatency);
        Render();
    }

    private void BuildRateHint()
    {
        _rateHint.CornerRadius = new(8);
        _rateHint.Padding = new(12, 10, 12, 10);
        _rateHint.Visibility = Visibility.Collapsed;
        AutomationProperties.SetAutomationId(_rateHint, "CableRateHint");
        AutomationProperties.SetAutomationId(_rateChain, "CableRateChain");
        AutomationProperties.SetAutomationId(_rateDetailsToggle, "CableRateDetailsToggle");
        _rateChain.IsTextSelectionEnabled = true;
        var icon = new FontIcon { Glyph = "", FontSize = 16, VerticalAlignment = VerticalAlignment.Top, Margin = new(0, 2, 0, 0) };
        AutomationProperties.SetName(icon, "Sample rates differ");
        var head = new Grid { ColumnSpacing = 12 };
        head.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        head.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        var text = new StackPanel { Spacing = 2 };
        text.Children.Add(TextStyles.Text("Sample rates differ", TextStyles.BodyStrong));
        text.Children.Add(_rateSummary);
        head.Children.Add(icon);
        head.Children.Add(text); Grid.SetColumn(text, 1);

        _rateDetails.Children.Add(_rateChain);
        _rateDetails.Children.Add(_rateCost);
        _rateDetails.Children.Add(_rateAdvice);

        // Switching cables is yap's own output setting; Windows formats stay the user's.
        _rateSwitch.Click += async (_, _) =>
        {
            if (RateHint?.Switch is { } other) { await RunAsync(CableAction.Use, other); }
        };
        var sound = new Button { Content = "Windows sound settings", CornerRadius = new(8), BorderThickness = new(0), Padding = new(10, 5, 10, 5) };
        sound.Click += (_, _) => OpenLink("ms-settings:sound");
        _rateDetailsToggle.Click += (_, _) => SetRateDetailsOpen(_rateDetails.Visibility != Visibility.Visible);
        var hide = new Button { Content = "Hide", Style = TextStyles.Get("QuietButtonStyle"), CornerRadius = new(8), BorderThickness = new(0), Padding = new(10, 5, 10, 5) };
        AutomationProperties.SetName(hide, "Hide the sample rate hint until the rates change");
        hide.Click += (_, _) =>
        {
            if (RateHint is not { } hint) { return; }
            DismissedRateHint = hint.Key;
            RateHintDismissed?.Invoke(this, hint.Key);
            Render();
        };
        var actions = new FlowPanel { Margin = new(28, 0, 0, 0) };
        actions.Children.Add(_rateSwitch);
        actions.Children.Add(sound);
        actions.Children.Add(_rateDetailsToggle);
        actions.Children.Add(hide);
        var body = new StackPanel { Spacing = 8 };
        body.Children.Add(head);
        body.Children.Add(actions);
        body.Children.Add(_rateDetails);
        _rateHint.Child = body;
    }

    private void SetRateDetailsOpen(bool open)
    {
        _rateDetails.Visibility = open ? Visibility.Visible : Visibility.Collapsed;
        _rateDetailsToggle.Content = open ? "Hide details" : "Details";
        AutomationProperties.SetName(_rateDetailsToggle, open ? "Hide sample rate details" : "Show sample rate details");
    }

    private void RenderRateHint()
    {
        RateHint = Status?.Stage == CableStage.Routed && _running && _audioProblem is null
            ? RateMatch.Evaluate(_streams, _lowLatency, Status.Cable, Cables) : null;
        var show = RateHint is { } hint && hint.Key != DismissedRateHint;
        _rateHint.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        if (!show || RateHint is not { } shown) { return; }
        if (_rateDetailsKey != shown.Key)
        {
            _rateDetailsKey = shown.Key;
            SetRateDetailsOpen(false);
        }
        _rateSummary.Text = shown.Summary;
        _rateChain.Text = shown.Chain;
        _rateCost.Text = shown.Cost;
        _rateAdvice.Text = shown.Switch is { } other
            ? $"{other.Name} already runs at {RateMatch.Rate(_streams!.Capture.SampleRate)} on both sides. {shown.Advice}"
            : shown.Advice;
        _rateSwitch.Visibility = shown.Switch is null ? Visibility.Collapsed : Visibility.Visible;
        if (shown.Switch is { } target)
        {
            var label = $"Use {target.Name}";
            _rateSwitch.Content = label;
            AutomationProperties.SetName(_rateSwitch, $"{label}, which matches your microphone's rate");
            _rateSwitch.IsEnabled = !Busy && _connected;
        }
    }

    /// <summary>Looks at Windows again. Safe to call often; only the latest look is shown.</summary>
    public async Task RefreshAsync()
    {
        if (_routing is not { } routing || await routing.RefreshAsync() is null) { return; }
        _loaded = true;
        Render();
    }

    private void Render()
    {
        if (!_loaded) { return; }
        var cable = CableSetup.Choose(Cables, _renderDeviceId);
        if (Status?.Cable?.Recording.Id != cable?.Recording.Id) { SignalVerified = false; _hearingRun?.Cancel(); _hearingRow.Visibility = Visibility.Collapsed; }
        Status = CableSetup.Evaluate(cable, _renderDeviceId, _running, _muted, _inputDeviceId, _audioProblem);

        // The card is about one cable; the others are one click away.
        var usingCable = CableSetup.InUse(Cables, _renderDeviceId) is not null;
        _otherRows.Children.Clear();
        foreach (var other in Cables.Where(other => other != cable)) { _otherRows.Children.Add(OtherRow(other, usingCable)); }
        _others.Visibility = _otherRows.Children.Count > 0 ? Visibility.Visible : Visibility.Collapsed;

        _summary.Text = Status is { Stage: CableStage.Routed, Working: true, Cable: { } active }
            ? $"Connected to {active.Name}. Select the microphone below in Discord or OBS."
            : Status.Summary;
        var allOk = Status.Checks.Count > 0 && Status.Checks.All(c => c.Ok);
        _checks.Children.Clear();
        _passedChecks.Children.Clear();
        if (allOk)
        {
            foreach (var check in Status.Checks) { _passedChecks.Children.Add(CheckRow(check)); }
            _checks.Visibility = Visibility.Collapsed;
            _checksExpander.Header = $"All checks passed ({Status.Checks.Count}/{Status.Checks.Count})";
            _checksExpander.Visibility = Visibility.Visible;
        }
        else
        {
            foreach (var check in Status.Checks) { _checks.Children.Add(CheckRow(check)); }
            _checks.Visibility = Status.Checks.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
            _checksExpander.Visibility = Visibility.Collapsed;
        }

        UpdateBadge(Status);
        RenderRateHint();

        _primary.Content = Status.PrimaryLabel;
        _primary.Visibility = Status.Primary == CableAction.None ? Visibility.Collapsed : Visibility.Visible;
        // Getting a cable only opens a web page; everything else needs the engine.
        _primary.IsEnabled = !Busy && (_connected || Status.Primary == CableAction.GetCable);
        _setupOptions.Visibility = Status.Stage == CableStage.NoCable ? Visibility.Collapsed : Visibility.Visible;
        _setupOptions.IsEnabled = !Busy;

        _microphoneName.Text = cable?.Recording.Name ?? string.Empty;
        _appMicrophone.Visibility = Status.Stage == CableStage.Routed ? Visibility.Visible : Visibility.Collapsed;
        // Only while sound can reach the cable; an earlier verdict goes with a change of route.
        _hearingButton.Visibility = Status.Stage == CableStage.Routed && _running && _audioProblem is null && CheckHearing is not null
            ? Visibility.Visible : Visibility.Collapsed;
        _hearingButton.IsEnabled = _connected && _hearingRun is null;
        if (Status.Stage != CableStage.Routed) { _hearingRun?.Cancel(); _hearingRow.Visibility = Visibility.Collapsed; }
        StatusChanged?.Invoke(this, EventArgs.Empty);
    }

    /// <summary>
    /// Listens to the cable's recording side, as Discord would, until yap's sound is found
    /// there, is clearly missing, or nobody spoke for a while.
    /// </summary>
    private async Task CheckHearingAsync()
    {
        if (CheckHearing is not { } check || _hearingRun is not null || Status?.Cable is not { } cable) { return; }
        using var run = _hearingRun = new CancellationTokenSource(TimeSpan.FromSeconds(30));
        SignalVerified = false;
        StatusChanged?.Invoke(this, EventArgs.Empty);
        _hearingButton.IsEnabled = false;
        _hearingRow.Visibility = Visibility.Visible;
        var started = DateTime.UtcNow;
        try
        {
            MicChain.EngineClient.CableHearing? first = null;
            while (!run.IsCancellationRequested)
            {
                var latest = await check(run.Token);
                run.Token.ThrowIfCancellationRequested();
                if (latest is null) { ShowHearing(Hearing.NotHeard, "yap could not listen to the cable. Make sure audio is running and check again."); return; }
                first ??= latest;
                var (verdict, text) = CableSetup.JudgeHearing(first, latest, _muted, DateTime.UtcNow - started, cable.Recording.Name);
                SignalVerified = verdict == Hearing.Heard;
                ShowHearing(verdict, text);
                StatusChanged?.Invoke(this, EventArgs.Empty);
                if (verdict != Hearing.Listening) { return; }
                await Task.Delay(700, run.Token);
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception error) when (error is MicChain.EngineClient.EngineException or IOException or ObjectDisposedException)
        {
            ShowHearing(Hearing.NotHeard, $"yap could not listen to the cable: {error.Message}");
        }
        finally
        {
            _hearingRun = null;
            _hearingButton.IsEnabled = _connected;
        }
    }

    private void UpdateBadge(CableStatus status)
    {
        var (text, bg, fg) = status switch
        {
            { Working: true } => ("Ready",
                Windows.UI.Color.FromArgb(44, 166, 255, 0),
                Windows.UI.Color.FromArgb(255, 166, 255, 0)),
            { Stage: CableStage.NoCable } => ("No cable",
                Windows.UI.Color.FromArgb(30, 160, 160, 160),
                Windows.UI.Color.FromArgb(255, 170, 170, 170)),
            { Stage: CableStage.Ready } => ("Available",
                Windows.UI.Color.FromArgb(36, 90, 169, 230),
                Windows.UI.Color.FromArgb(255, 120, 195, 255)),
            _ => ("Action needed",
                Windows.UI.Color.FromArgb(44, 255, 196, 0),
                Windows.UI.Color.FromArgb(255, 255, 206, 64)),
        };
        if (ActualTheme == ElementTheme.Light)
        {
            fg = status switch
            {
                { Working: true } => Windows.UI.Color.FromArgb(255, 43, 94, 0),
                { Stage: CableStage.Ready } => Windows.UI.Color.FromArgb(255, 0, 76, 136),
                { Stage: CableStage.NoCable } => Windows.UI.Color.FromArgb(255, 75, 75, 75),
                _ => Windows.UI.Color.FromArgb(255, 107, 67, 0),
            };
        }
        _statusBadgeText.Text = text;
        _statusBadge.Background = new Microsoft.UI.Xaml.Media.SolidColorBrush(bg);
        _statusBadgeText.Foreground = new Microsoft.UI.Xaml.Media.SolidColorBrush(fg);
    }

    private void ShowHearing(Hearing verdict, string text)
    {
        _hearingIcon.Glyph = verdict switch { Hearing.Heard => "\uE73E", Hearing.NotHeard => "\uE7BA", _ => "\uE720" };
        AutomationProperties.SetName(_hearingIcon, verdict switch { Hearing.Heard => "Heard", Hearing.NotHeard => "Not heard", _ => "Listening" });
        _hearingText.Text = text;
    }

    private Grid CheckRow(CableCheck check)
    {
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var icon = new FontIcon { Glyph = check.Ok ? "" : "", FontSize = 16, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(icon, check.Ok ? "OK" : "Needs attention");
        var text = TextStyles.Text(check.Text, check.Ok ? TextStyles.SecondaryBody : TextStyles.Body, wrap: true);
        text.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(icon);
        row.Children.Add(text); Grid.SetColumn(text, 1);
        if (check.Fix != CableAction.None)
        {
            var fix = new Button { Content = check.FixLabel, VerticalAlignment = VerticalAlignment.Center, IsEnabled = !Busy && _connected, Style = TextStyles.Get("AccentButtonStyle"), CornerRadius = new(8), BorderThickness = new(0) };
            AutomationProperties.SetName(fix, $"{check.FixLabel}: {check.Text}");
            fix.Click += async (_, _) => await RunAsync(check.Fix);
            row.Children.Add(fix); Grid.SetColumn(fix, 2);
        }
        return row;
    }

    private Grid OtherRow(Cable cable, bool usingAnotherCable)
    {
        var row = new Grid { ColumnSpacing = 12 };
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var text = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        text.Children.Add(TextStyles.Text(cable.Name, TextStyles.Body, wrap: true));
        text.Children.Add(TextStyles.Text(CableSetup.Describe(cable, _renderDeviceId), TextStyles.SecondaryCaption, wrap: true));
        var label = CableSetup.SwitchLabel(cable, usingAnotherCable);
        var use = new Button { Content = label, VerticalAlignment = VerticalAlignment.Center, IsEnabled = !Busy && _connected, CornerRadius = new(8), BorderThickness = new(0) };
        AutomationProperties.SetName(use, $"{label}: {cable.Name}");
        use.Click += async (_, _) => await RunAsync(CableAction.Use, cable);
        row.Children.Add(text);
        row.Children.Add(use); Grid.SetColumn(use, 1);
        return row;
    }

    private async Task RunAsync(CableAction action, Cable? target = null)
    {
        if (Busy || Status is not { } status || _routing is not { } routing) { return; }
        if (action == CableAction.GetCable) { await ShowSetupOptionsAsync(); return; }
        if (action == CableAction.ChooseInput) { ChooseInput?.Invoke(); return; }
        var cable = target ?? status.Cable;
        var change = action == CableAction.Use && cable is not null
            ? await routing.UseAsync(cable)
            : await routing.RepairAsync(action, cable);
        await PresentResultAsync(change.Problem, action is CableAction.Use or CableAction.MatchFormats or CableAction.ResetLevels);
    }

    /// <param name="changedWindows">The change touched Windows endpoints: wait for them to settle, and offer sound settings on a problem.</param>
    internal async Task PresentResultAsync(string? problem, bool changedWindows = false)
    {
        // Windows settles a changed endpoint over a few hundred milliseconds.
        if (changedWindows) { await Task.Delay(600); }
        await RefreshAsync();
        ShowResult(problem ?? string.Empty, changedWindows && problem is not null);
    }

    private void ShowResult(string text, bool offerSoundSettings = false)
    {
        _result.Text = text;
        _result.Visibility = text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        _soundSettings.Visibility = offerSoundSettings ? Visibility.Visible : Visibility.Collapsed;
    }

    private ContentDialog? _setupDialog;

    private async Task ShowSetupOptionsAsync()
    {
        if (XamlRoot is not { } root || _setupDialog is not null) { return; }
        var options = new StackPanel { Spacing = 12 };
        var launchProblem = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);

        options.Children.Add(TextStyles.Text("Already use Steam? Install its audio driver. Otherwise choose VB-CABLE below.", TextStyles.Body, wrap: true));
        AddOption("Steam Streaming Microphone",
            "Steam can install its audio driver directly. Keep Steam updated and approve the Valve installer if Windows asks.",
            "Install Steam audio driver", SteamDriverInstall);
        AddLink("Download Steam", "https://store.steampowered.com/about/");
        AddLink("Steam Remote Play help", "https://help.steampowered.com/en/faqs/view/0689-74B8-92AC-10F2");
        var checkSteam = new HyperlinkButton { Content = "Check for Steam microphone", Padding = new(0) };
        checkSteam.Click += async (_, _) =>
        {
            await RefreshAsync();
            var steam = Cables.FirstOrDefault(cable => cable.Playback.Name.Contains("Steam Streaming Microphone", StringComparison.OrdinalIgnoreCase));
            launchProblem.Text = steam is null
                ? "Steam’s microphone hasn’t appeared yet. If you declined the Windows prompt, try Install Steam audio driver again. If Steam opens without installing anything, update Steam or use VB-CABLE."
                : "Steam’s cable is available. Choose Done, then Connect to other apps.";
        };
        options.Children.Add(checkSteam);
        options.Children.Add(launchProblem);

        AddOption("VB-CABLE",
            "The vendor installer needs administrator approval and a restart. After restarting, reopen setup and choose Recheck.",
            "Get VB-CABLE", "https://vb-audio.com/Cable/");

        _setupDialog = new ContentDialog
        {
            Title = "Set up a virtual cable",
            XamlRoot = root,
            Content = new ScrollViewer { Content = options, VerticalScrollBarVisibility = ScrollBarVisibility.Auto },
            CloseButtonText = "Done",
            DefaultButton = ContentDialogButton.Close,
        };
        try { await _setupDialog.ShowAsync(); }
        finally { _setupDialog = null; }
        await RefreshAsync();

        void AddOption(string title, string description, string button, string target)
        {
            options.Children.Add(TextStyles.Text(title, TextStyles.BodyStrong, wrap: true));
            options.Children.Add(TextStyles.Text(description, TextStyles.SecondaryBody, wrap: true));
            AddLink(button, target);
        }

        void AddLink(string label, string target)
        {
            var link = new HyperlinkButton { Content = label, Padding = new(0) };
            link.Click += (_, _) =>
            {
                var problem = TryOpenLink(target);
                if (target == SteamDriverInstall)
                {
                    launchProblem.Text = problem is null
                        ? "Installation requested in Steam. When it finishes, choose Check for Steam microphone."
                        : $"Could not open Steam’s installer. Install or update the Steam desktop client and try again. Windows reported: {problem}";
                }
                else { launchProblem.Text = problem is null ? string.Empty : $"Could not open {label}. {problem}"; }
            };
            options.Children.Add(link);
        }
    }

    private void OpenLink(string target)
    {
        if (TryOpenLink(target) is { } problem) { ShowResult($"Could not open Windows sound settings. {problem}"); }
    }

    private static string? TryOpenLink(string target)
    {
        try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(target) { UseShellExecute = true })?.Dispose(); }
        catch (Exception error) when (error is System.ComponentModel.Win32Exception or InvalidOperationException) { return error.Message; }
        return null;
    }
}
