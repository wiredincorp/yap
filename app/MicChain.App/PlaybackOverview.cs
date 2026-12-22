using MicChain.EngineClient;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace MicChain.App;

/// <summary>
/// Focused playback EQ and live key detector for the Headphones page.
/// Only the visible overview consumes the headphone analyzer; key detection
/// reads the pre-EQ input spectrum so EQ changes do not shift the estimate.
/// </summary>
internal sealed class PlaybackOverview : UserControl
{
    private static readonly Windows.UI.Color GoodColor = Windows.UI.Color.FromArgb(255, 166, 255, 0);
    private static readonly Windows.UI.Color CautionColor = Windows.UI.Color.FromArgb(255, 255, 196, 0);
    private static readonly Windows.UI.Color ProblemColor = Windows.UI.Color.FromArgb(255, 232, 72, 85);
    private static readonly Windows.UI.Color NeutralColor = Windows.UI.Color.FromArgb(255, 138, 138, 138);

    private readonly Ellipse _dot = new() { Width = 8, Height = 8, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock _routeLine = TextStyles.Text("", TextStyles.BodyStrong);
    private readonly TextBlock _routeState = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly ScaleTransform _beforeScale = new() { ScaleX = 0 };
    private readonly ScaleTransform _afterScale = new() { ScaleX = 0 };
    private readonly TextBlock _signal = TextStyles.Text("", TextStyles.TertiaryCaption);

    private readonly PlaybackKey _key = new();
    private readonly TextBlock _keyBadge = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly TextBlock _keyValue = new()
    {
        FontSize = 26,
        FontWeight = FontWeights.SemiBold,
        Margin = new(0),
        TextTrimming = TextTrimming.CharacterEllipsis,
    };
    private readonly TextBlock _keyStatus = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly ScaleTransform[] _chromaScales = new ScaleTransform[12];

    private readonly TextBlock _eqStatus = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly Button _resetEq = new()
    {
        Content = "Flat",
        Height = 30,
        Padding = new(12, 0, 12, 0),
        CornerRadius = new(8),
        BorderThickness = new(0),
    };
    private readonly Button _openEq = new()
    {
        Content = "Full EQ",
        Height = 30,
        Padding = new(12, 0, 12, 0),
        CornerRadius = new(8),
        BorderThickness = new(0),
    };
    private readonly Grid _eqDeck = new() { ColumnSpacing = 6, Margin = new(0, 10, 0, 0) };
    private readonly Slider[] _bandSliders = new Slider[PlaybackEq.Controls.Count];
    private readonly TextBlock[] _bandValues = new TextBlock[PlaybackEq.Controls.Count];

    private HeadphoneStage _stage = HeadphoneStage.NotSetUp;
    private bool _running;
    private bool _allowed = true;
    private bool _syncing;
    private DateTime _lastSignal;

    public Button Devices { get; } = new()
    {
        Content = "Devices",
        Height = 32,
        Padding = new(12, 0, 12, 0),
        CornerRadius = new(8),
        BorderThickness = new(0),
    };

    public Button FixAction { get; } = new()
    {
        Height = 32,
        Padding = new(12, 0, 12, 0),
        CornerRadius = new(8),
        BorderThickness = new(0),
        Style = TextStyles.Get("AccentButtonStyle"),
        Visibility = Visibility.Collapsed,
    };

    public event Action<int, float>? BandChanged;
    public event Action? ResetEqClicked;
    public event Action? OpenDetailedEqClicked;

    public PlaybackOverview()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;

        var body = new StackPanel
        {
            Spacing = 12,
            MaxWidth = 660,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Top,
            Padding = new(0, 2, 0, 8),
        };
        body.Children.Add(BuildRouteCard());
        body.Children.Add(BuildKeyCard());
        body.Children.Add(BuildEqCard());

        var note = TextStyles.Text("Playback only. Your microphone chain stays independent.", TextStyles.TertiaryCaption, wrap: true);
        note.TextAlignment = TextAlignment.Center;
        note.Margin = new(0, 2, 0, 0);
        body.Children.Add(note);

        var scroll = new ScrollViewer
        {
            Content = body,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            HorizontalScrollMode = ScrollMode.Disabled,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        };
        scroll.SizeChanged += (_, e) => body.Width = Math.Max(0, Math.Min(660, e.NewSize.Width));
        Content = scroll;
        RenderKey(live: false);
    }

    private Border BuildRouteCard()
    {
        AutomationProperties.SetAutomationId(_routeLine, "PlaybackRouteLine");
        AutomationProperties.SetAutomationId(Devices, "PlaybackDevices");
        AutomationProperties.SetAutomationId(FixAction, "PlaybackFixAction");

        var routeHeader = new Grid { ColumnSpacing = 8 };
        routeHeader.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        routeHeader.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        routeHeader.Children.Add(_dot);
        routeHeader.Children.Add(_routeLine);
        Grid.SetColumn(_routeLine, 1);

        var info = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        info.Children.Add(routeHeader);
        info.Children.Add(_routeState);

        var actions = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            VerticalAlignment = VerticalAlignment.Center,
        };
        actions.Children.Add(FixAction);
        actions.Children.Add(Devices);

        var top = new Grid { ColumnSpacing = 12 };
        top.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        top.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        top.Children.Add(info);
        top.Children.Add(actions);
        Grid.SetColumn(actions, 1);

        var meters = new Grid { ColumnSpacing = 10, Margin = new(0, 8, 0, 0) };
        meters.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        meters.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        meters.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        var beforeMeter = BuildLevelBar("In", "Playback before effects", _beforeScale);
        var afterMeter = BuildLevelBar("Out", "Playback after effects", _afterScale);
        _signal.VerticalAlignment = VerticalAlignment.Center;
        meters.Children.Add(beforeMeter);
        meters.Children.Add(afterMeter);
        Grid.SetColumn(afterMeter, 1);
        meters.Children.Add(_signal);
        Grid.SetColumn(_signal, 2);

        var card = TextStyles.Card(new StackPanel { Spacing = 2, Children = { top, meters } });
        card.Padding = new(16, 12, 16, 12);
        AutomationProperties.SetName(card, "Playback route");
        return card;
    }

    private static Grid BuildLevelBar(string label, string accessibleName, ScaleTransform scale)
    {
        var row = new Grid { ColumnSpacing = 6 };
        row.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        row.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        var caption = TextStyles.Text(label, TextStyles.TertiaryCaption);
        caption.VerticalAlignment = VerticalAlignment.Center;
        var fill = new Border
        {
            Style = TextStyles.Get("AmountFillStyle"),
            CornerRadius = new(2),
            HorizontalAlignment = HorizontalAlignment.Stretch,
            VerticalAlignment = VerticalAlignment.Stretch,
            RenderTransformOrigin = new(0, 0.5),
            RenderTransform = scale,
        };
        var track = new Border
        {
            Style = TextStyles.Get("AmountTrackStyle"),
            CornerRadius = new(2),
            Height = 4,
            VerticalAlignment = VerticalAlignment.Center,
            Child = fill,
        };
        AutomationProperties.SetName(track, accessibleName);
        row.Children.Add(caption);
        row.Children.Add(track);
        Grid.SetColumn(track, 1);
        return row;
    }

    private Border BuildKeyCard()
    {
        var header = new Grid { ColumnSpacing = 8 };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });

        var titleRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        titleRow.Children.Add(TextStyles.Text("Key detector", TextStyles.BodyStrong));
        var scope = TextStyles.Text("Pre-EQ playback", TextStyles.TertiaryCaption);
        scope.VerticalAlignment = VerticalAlignment.Center;
        titleRow.Children.Add(scope);

        _keyBadge.VerticalAlignment = VerticalAlignment.Center;
        header.Children.Add(titleRow);
        header.Children.Add(_keyBadge);
        Grid.SetColumn(_keyBadge, 1);

        AutomationProperties.SetAutomationId(_keyValue, "PlaybackKeyValue");
        AutomationProperties.SetLiveSetting(_keyValue, AutomationLiveSetting.Polite);
        AutomationProperties.SetAutomationId(_keyStatus, "PlaybackKeyStatus");

        var readout = new StackPanel { Spacing = 2, Margin = new(0, 6, 0, 10) };
        readout.Children.Add(_keyValue);
        readout.Children.Add(_keyStatus);

        var chromaGrid = new Grid { ColumnSpacing = 4 };
        for (var i = 0; i < 12; i++)
        {
            chromaGrid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
            var scale = new ScaleTransform { ScaleY = 0 };
            _chromaScales[i] = scale;
            var fill = new Border
            {
                Style = TextStyles.Get("AmountFillStyle"),
                CornerRadius = new(3),
                HorizontalAlignment = HorizontalAlignment.Stretch,
                VerticalAlignment = VerticalAlignment.Stretch,
                RenderTransformOrigin = new(0.5, 1),
                RenderTransform = scale,
            };
            var track = new Border
            {
                Style = TextStyles.Get("AmountTrackStyle"),
                CornerRadius = new(3),
                Height = 26,
                Child = fill,
            };
            var note = TextStyles.Text(PlaybackKey.Note(i), TextStyles.TertiaryCaption);
            note.HorizontalAlignment = HorizontalAlignment.Center;
            note.FontSize = 11;
            var column = new StackPanel { Spacing = 4, Children = { track, note } };
            chromaGrid.Children.Add(column);
            Grid.SetColumn(column, i);
        }
        AutomationProperties.SetName(chromaGrid, "Pitch class activity");

        var card = TextStyles.Card(new StackPanel { Children = { header, readout, chromaGrid } });
        card.Padding = new(16, 14, 16, 14);
        AutomationProperties.SetName(card, "Playback key detector");
        return card;
    }

    private Border BuildEqCard()
    {
        AutomationProperties.SetAutomationId(_eqStatus, "PlaybackEqStatus");
        AutomationProperties.SetAutomationId(_resetEq, "PlaybackEqReset");
        AutomationProperties.SetName(_resetEq, "Reset playback EQ to flat");
        ToolTipService.SetToolTip(_resetEq, "Reset all 5 quick EQ bands to 0 dB");
        _resetEq.Click += (_, _) => ResetEqClicked?.Invoke();

        AutomationProperties.SetAutomationId(_openEq, "PlaybackEqDetailed");
        AutomationProperties.SetName(_openEq, "Open full EQ editor");
        ToolTipService.SetToolTip(_openEq, "Open the parametric EQ editor for Q, shape and dynamic bands");
        _openEq.Click += (_, _) => OpenDetailedEqClicked?.Invoke();

        var titles = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
        titles.Children.Add(TextStyles.Text("Playback EQ", TextStyles.BodyStrong));
        titles.Children.Add(_eqStatus);

        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        buttons.Children.Add(_resetEq);
        buttons.Children.Add(_openEq);

        var header = new Grid { ColumnSpacing = 8 };
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.Children.Add(titles);
        header.Children.Add(buttons);
        Grid.SetColumn(buttons, 1);

        for (var i = 0; i < PlaybackEq.Controls.Count; i++)
        {
            var index = i;
            var info = PlaybackEq.Controls[i];
            _eqDeck.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });

            var valueText = TextStyles.Text("0 dB", TextStyles.SecondaryCaption);
            valueText.HorizontalAlignment = HorizontalAlignment.Center;
            valueText.Margin = new(0);
            _bandValues[i] = valueText;

            var slider = new Slider
            {
                Orientation = Orientation.Vertical,
                Minimum = -PlaybackEq.SliderRangeDb,
                Maximum = PlaybackEq.SliderRangeDb,
                StepFrequency = 0.5,
                SmallChange = 0.5,
                LargeChange = 2,
                Value = 0,
                Height = 132,
                HorizontalAlignment = HorizontalAlignment.Center,
                IsThumbToolTipEnabled = false,
            };
            AutomationProperties.SetAutomationId(slider, $"PlaybackEqBand{i}");
            AutomationProperties.SetName(slider, $"{info.Label} {info.FrequencyLabel}");
            ToolTipService.SetToolTip(slider, $"{info.Label} ({info.FrequencyLabel}). Double-click to reset.");
            slider.ValueChanged += (_, e) =>
            {
                if (_syncing) { return; }
                var gain = (float)Math.Round(e.NewValue * 2, MidpointRounding.AwayFromZero) / 2f;
                FormatBandValue(index, gain);
                BandChanged?.Invoke(index, gain);
            };
            slider.DoubleTapped += (_, _) =>
            {
                if (slider.IsEnabled) { slider.Value = 0; }
            };
            _bandSliders[i] = slider;

            var label = TextStyles.Text(info.Label, TextStyles.Caption);
            label.HorizontalAlignment = HorizontalAlignment.Center;
            var freq = TextStyles.Text(info.FrequencyLabel, TextStyles.TertiaryCaption);
            freq.HorizontalAlignment = HorizontalAlignment.Center;

            var column = new StackPanel
            {
                Spacing = 4,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                Children = { valueText, slider, label, freq },
            };
            _eqDeck.Children.Add(column);
            Grid.SetColumn(column, i);
        }

        var card = TextStyles.Card(new StackPanel { Children = { header, _eqDeck } });
        card.Padding = new(16, 14, 16, 14);
        AutomationProperties.SetName(card, "Playback equalizer");
        return card;
    }

    public void Update(HeadphoneGuidance guide, HeadphoneSettings? settings, ChainConfig? chain, bool allowed)
    {
        _stage = guide.Stage;
        _running = guide.Stage == HeadphoneStage.Running;
        _allowed = allowed;

        _dot.Fill = new SolidColorBrush(guide.Tone switch
        {
            HeadphoneTone.Good => GoodColor,
            HeadphoneTone.Caution => CautionColor,
            HeadphoneTone.Problem => ProblemColor,
            _ => NeutralColor,
        });

        _routeLine.Text = guide.Route ?? guide.Stage switch
        {
            HeadphoneStage.Disconnected => "Audio engine disconnected",
            HeadphoneStage.Unsupported => "Audio engine needs restart",
            _ => "Set up playback route",
        };
        ToolTipService.SetToolTip(_routeLine, _routeLine.Text);

        _routeState.Text = guide.Stage switch
        {
            HeadphoneStage.NotSetUp => "Choose a spare virtual cable and your headphones.",
            HeadphoneStage.Off when guide.Action == HeadphoneAction.PlayOnHeadphones => guide.Message,
            HeadphoneStage.Off => "Off. Your headphones play normally.",
            HeadphoneStage.Starting => "Starting playback routing...",
            HeadphoneStage.Running when guide.Tone == HeadphoneTone.Good => "On. All Windows playback runs through this chain.",
            HeadphoneStage.Running => "On. Only apps sent to the selected cable run through this chain.",
            _ => guide.Message,
        };

        var showFix = guide.Action is HeadphoneAction.RouteWindows or HeadphoneAction.PlayOnHeadphones;
        FixAction.Visibility = showFix ? Visibility.Visible : Visibility.Collapsed;
        FixAction.Content = guide.ActionLabel;
        FixAction.IsEnabled = allowed;
        AutomationProperties.SetName(FixAction, guide.ActionLabel ?? string.Empty);

        var setUpFirst = guide.Stage == HeadphoneStage.NotSetUp;
        Devices.Content = setUpFirst ? "Set up" : guide.Stage == HeadphoneStage.Failed ? "Change devices" : "Devices";
        AutomationProperties.SetName(Devices, setUpFirst ? "Set up playback devices" : "Choose playback devices");
        var style = TextStyles.Get(setUpFirst || guide.Stage == HeadphoneStage.Failed ? "AccentButtonStyle" : "DefaultButtonStyle");
        if (Devices.Style != style) { Devices.Style = style; }
        Devices.IsEnabled = allowed && guide.Stage is not (HeadphoneStage.Disconnected or HeadphoneStage.Unsupported);

        UpdateChain(chain ?? settings?.Chain ?? new ChainConfig(false, []));

        if (!_running) { ShowSignal(null); }
        else if (_lastSignal == default) { _signal.Text = "Waiting for sound"; }
    }

    public void UpdateChain(ChainConfig chain)
    {
        var effects = chain.Effects;
        var quickIndex = PlaybackEq.Find(effects);
        var quickEq = quickIndex >= 0 ? effects[quickIndex] : null;
        var bands = PlaybackEq.Bands(quickEq);
        var hasAdjustment = PlaybackEq.HasAdjustment(quickEq);
        var hasCustomEq = PlaybackEq.HasCustomEq(effects);
        var otherCount = effects.Count - (quickIndex >= 0 ? 1 : 0);

        _syncing = true;
        try
        {
            for (var i = 0; i < _bandSliders.Length; i++)
            {
                var gain = i < bands.Count ? bands[i].GainDb : 0f;
                var clamped = Math.Clamp(gain, -PlaybackEq.SliderRangeDb, PlaybackEq.SliderRangeDb);
                if (Math.Abs(_bandSliders[i].Value - clamped) > 0.01)
                {
                    _bandSliders[i].Value = clamped;
                }
                _bandSliders[i].IsEnabled = _allowed;
                FormatBandValue(i, gain);
            }
        }
        finally { _syncing = false; }

        _resetEq.IsEnabled = _allowed && hasAdjustment;
        _openEq.IsEnabled = _allowed;
        _eqDeck.Opacity = chain.Bypassed || quickEq is { Enabled: false } ? 0.6 : 1.0;

        _eqStatus.Text = chain.Bypassed ? "Chain bypassed"
            : quickEq is { Enabled: false } ? "EQ turned off in chain"
            : hasCustomEq ? "Custom EQ in chain. Move a slider to add 5-band EQ."
            : otherCount > 0 ? $"5-band EQ · {otherCount} other {(otherCount == 1 ? "effect" : "effects")} in chain"
            : hasAdjustment ? "5-band EQ active"
            : "5-band EQ · Flat";
    }

    public void ShowSignal(AnalysisSnapshot? sample)
    {
        static double Activity(float[] spectrum)
        {
            float peak = -60;
            foreach (var db in spectrum) { if (float.IsFinite(db) && db > peak) { peak = db; } }
            return Math.Clamp((peak + 60) / 60.0, 0, 1);
        }

        double input = 0, output = 0;
        if (_running && sample is not null)
        {
            input = Activity(sample.Input);
            output = Activity(sample.Output);
            _key.Observe(sample.Input, Environment.TickCount64);
        }
        else
        {
            _key.Clear();
        }

        _beforeScale.ScaleX = input;
        _afterScale.ScaleX = output;

        if (!_running || sample is null) { _lastSignal = default; }
        else if (input > 0.01) { _lastSignal = DateTime.UtcNow; }

        var signalText = !_running ? "Inactive"
            : DateTime.UtcNow - _lastSignal > TimeSpan.FromSeconds(2) ? "Waiting for sound"
            : "Live audio";
        if (_signal.Text != signalText) { _signal.Text = signalText; }

        RenderKey(live: _running && sample is not null);
    }

    private void RenderKey(bool live)
    {
        if (!live)
        {
            SetKeyDisplay(
                badge: "Off",
                value: _stage switch
                {
                    HeadphoneStage.NotSetUp => "Not set up",
                    HeadphoneStage.Starting => "Starting",
                    HeadphoneStage.Off => "Off",
                    _ => "Unavailable",
                },
                status: _stage switch
                {
                    HeadphoneStage.NotSetUp => "Set up playback devices to detect key from live audio.",
                    HeadphoneStage.Starting => "Waiting for the headphone stream to start.",
                    HeadphoneStage.Off => "Turn on Headphone EQ to detect key from playback.",
                    _ => "Fix playback devices to resume key detection.",
                },
                accented: false);
            ResetChromaBars();
            return;
        }

        switch (_key.State)
        {
            case PlaybackKeyState.Detected when _key.Estimate is { } estimate:
                SetKeyDisplay("Live", estimate, "Detected from pre-EQ playback.", accented: true);
                break;
            case PlaybackKeyState.Gathering:
                SetKeyDisplay("Listening", "Listening...", "Gathering enough tonal playback to estimate key.", accented: false);
                break;
            case PlaybackKeyState.Insufficient:
                SetKeyDisplay("Unclear", "Insufficient signal", "Audio is playing, but needs clearer melodic or harmonic content.", accented: false);
                break;
            default:
                SetKeyDisplay("Silence", "No signal", "Play audio through the selected playback cable to detect key.", accented: false);
                break;
        }

        if (_key.Silent)
        {
            ResetChromaBars();
            return;
        }

        var chroma = _key.Chroma;
        double peak = 0;
        for (var i = 0; i < chroma.Length; i++) { if (chroma[i] > peak) { peak = chroma[i]; } }
        for (var i = 0; i < _chromaScales.Length; i++)
        {
            _chromaScales[i].ScaleY = peak > 1e-6 ? Math.Clamp(chroma[i] / peak, 0, 1) : 0;
        }
    }

    private void SetKeyDisplay(string badge, string value, string status, bool accented)
    {
        if (_keyBadge.Text != badge) { _keyBadge.Text = badge; }
        if (_keyValue.Text != value) { _keyValue.Text = value; }
        if (_keyStatus.Text != status) { _keyStatus.Text = status; }
        var style = TextStyles.Get(accented ? "SettingsSectionStyle" : TextStyles.SecondaryBody);
        if (_keyValue.Style != style)
        {
            _keyValue.Style = style;
            _keyValue.Margin = new(0);
            _keyValue.FontSize = accented ? 28 : 22;
            _keyValue.FontWeight = FontWeights.SemiBold;
        }
    }

    private void ResetChromaBars()
    {
        for (var i = 0; i < _chromaScales.Length; i++)
        {
            if (_chromaScales[i].ScaleY != 0) { _chromaScales[i].ScaleY = 0; }
        }
    }

    private void FormatBandValue(int index, float gainDb)
    {
        var active = Math.Abs(gainDb) >= 0.05f;
        var text = active ? $"{gainDb:+0.#;-0.#;0} dB" : "0 dB";
        var block = _bandValues[index];
        if (block.Text != text) { block.Text = text; }
        var style = TextStyles.Get(active ? "SettingsSectionStyle" : TextStyles.SecondaryCaption);
        if (block.Style != style)
        {
            block.Style = style;
            block.Margin = new(0);
            block.FontSize = 12;
        }
    }
}
