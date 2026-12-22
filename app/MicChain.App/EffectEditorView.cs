using MicChain.EngineClient;
using Microsoft.UI;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;
using Windows.System;
using Windows.UI;

namespace MicChain.App;

/// <summary>
/// Native graphical editor for built-in chain effects with live FFT spectrum,
/// Pro-Q-inspired interactive multi-band &amp; dynamic EQ, live dynamics metering,
/// and precision audio faders.
/// </summary>
internal sealed class EffectEditorView : UserControl
{
    private enum AnalyzerMode { PrePost, Post, Pre, Off }

    private const double MinPlot = 180, MaxPlot = 460, PlotTop = 14, PlotBottom = 24, PlotLeft = 38, PlotRight = 14;
    private const double NodeRadius = 9, HitRadius = 15;
    private static readonly int[] EqRanges = [6, 12, 18, 30];

    private EffectConfig _value;
    private readonly Action<EffectConfig> _changed;
    private readonly string _label;

    // Layered plot surface: static grid/curve/nodes only redraw on parameter or size change;
    // spectrum and live dynamic/meter overlays update smoothly at 30 Hz.
    private readonly Border _plotFrame;
    private readonly Grid _plot = new() { Height = 210, MinWidth = 120, Background = new SolidColorBrush(Colors.Transparent), IsTabStop = true };
    private readonly Canvas _gridLayer = new() { IsHitTestVisible = false };
    private readonly Canvas _spectrumLayer = new() { IsHitTestVisible = false };
    private readonly Canvas _curveLayer = new() { IsHitTestVisible = false };
    private readonly Canvas _liveLayer = new() { IsHitTestVisible = false };
    private readonly Canvas _nodeLayer = new() { IsHitTestVisible = false };
    private readonly Canvas _hoverLayer = new() { IsHitTestVisible = false };

    // Reusable live-layer visuals to keep 30 Hz redraws allocation-light.
    private readonly Polygon _preSpecArea = new() { IsHitTestVisible = false };
    private readonly Polyline _preSpecLine = new() { StrokeThickness = 1, IsHitTestVisible = false };
    private readonly Polygon _postSpecArea = new() { IsHitTestVisible = false };
    private readonly Polyline _postSpecLine = new() { StrokeThickness = 1.25, IsHitTestVisible = false };
    private readonly Polyline _liveEqCurve = new() { StrokeThickness = 2.25, IsHitTestVisible = false };
    private readonly Ellipse _liveDynDot = new() { Width = 10, Height = 10, StrokeThickness = 2, IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly Rectangle _grTrack = new() { Width = 6, RadiusX = 3, RadiusY = 3, IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly Rectangle _grFill = new() { Width = 6, RadiusX = 3, RadiusY = 3, IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly TextBlock _grLabel = new() { FontSize = 10, IsHitTestVisible = false, Visibility = Visibility.Collapsed };

    // Limiter: your level over the last few seconds, before (orange) and after (accent) the limiter.
    private const int LimiterHistory = 150;
    private const double LimiterSeconds = 5;
    private readonly float[] _limDriven = new float[LimiterHistory];
    private readonly float[] _limOut = new float[LimiterHistory];
    private int _limHead, _limCount;
    private readonly Polygon _limDrivenArea = new() { IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly Polygon _limOutArea = new() { IsHitTestVisible = false, StrokeThickness = 1.25, Visibility = Visibility.Collapsed };
    private readonly Line _limCeiling = new() { IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly Border _limTag = new() { CornerRadius = new(5), Padding = new(6, 1, 6, 1), BorderThickness = new(1), IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly TextBlock _limTagText = new() { FontSize = 11, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, IsHitTestVisible = false };
    private readonly TextBlock _limIdle = new() { IsHitTestVisible = false, Visibility = Visibility.Collapsed, Text = "Start audio to see your level here." };

    private readonly Grid _header = new() { ColumnSpacing = 8, RowSpacing = 6 };
    private readonly StackPanel _plotTools = new() { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
    private readonly StackPanel _mainActions = new() { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock _plotTitle = TextStyles.Text("", TextStyles.BodyStrong);
    private readonly Border _meterPill;
    private readonly TextBlock _meterText = TextStyles.Text("", TextStyles.Caption);
    private readonly Button _analyzerButton;
    private readonly Button _scaleButton;
    private readonly ToggleSwitch _enabled = new() { OnContent = "On", OffContent = "Bypassed", MinWidth = 0, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock _description = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Border _knobDeck;
    private readonly Grid _parameters = new() { ColumnSpacing = 8, RowSpacing = 12, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly List<ParameterControl> _controls = [];
    private readonly List<Action<EffectConfig>> _refresh = [];

    // Hardware encoder accents (adapted cleanly in light/high-contrast).
    private static readonly Color TeLime = Color.FromArgb(255, 166, 255, 0);
    private static readonly Color TeOrange = Color.FromArgb(255, 255, 112, 67);
    private static readonly Color TeCyan = Color.FromArgb(255, 76, 201, 240);
    private static readonly Color TeChalk = Color.FromArgb(255, 224, 230, 220);

    private double? _viewport;
    private double? _activeSampleRate;
    /// <summary>What the connected engine can run, for choices only newer engines have.</summary>
    private readonly IReadOnlyCollection<string>? _capabilities;
    private int _columns;
    private bool _updating;
    private bool _dragging;
    private bool _highContrast;

    // Live analysis state.
    private AnalysisSnapshot? _analysis;
    private int _stageIndex = -1;
    private AnalyzerMode _analyzerMode = AnalyzerMode.PrePost;
    private int _eqRangeDb = 18;
    private bool _eqRangePinned;

    // Multi-band EQ & canvas interaction state.
    private int _band = -1;
    private int _dragBand = -1;
    private int _hoverBand = -1;
    private bool _dragDynamicRange;
    private Point _lastDragPos;
    private Point? _hoverPos;
    private long _lastPressTicks;
    private Point _lastPress;
    private float _rememberedDynRange = -6;
    private Action<double>? _layoutBandBar;
    private Action<double>? _layoutDeckHeader;
    private FlowPanel? _bandPills;
    private readonly List<(Button Button, Ellipse Dot, TextBlock Label)> _pillWidgets = [];
    private Button? _addPillButton;

    /// <summary>One color per band position, readable on light and dark plots.</summary>
    private static readonly Color[] BandColors =
    [
        Color.FromArgb(255, 255, 107, 107), Color.FromArgb(255, 255, 170, 64),
        Color.FromArgb(255, 240, 214, 64),  Color.FromArgb(255, 96, 214, 120),
        Color.FromArgb(255, 64, 200, 190),  Color.FromArgb(255, 90, 169, 255),
        Color.FromArgb(255, 167, 139, 250), Color.FromArgb(255, 244, 114, 182),
    ];

    private static readonly (EqShape Shape, string Name)[] Shapes =
    [
        (EqShape.Bell, "Bell"),
        (EqShape.LowShelf, "Low shelf"),
        (EqShape.HighShelf, "High shelf"),
        (EqShape.LowCut, "Low cut"),
        (EqShape.HighCut, "High cut"),
        (EqShape.Notch, "Notch"),
        (EqShape.BandPass, "Band pass"),
        (EqShape.TiltShelf, "Tilt shelf"),
    ];

    public EffectEditorView(EffectConfig value, string label, Action<EffectConfig> changed, double? sampleRate,
        IReadOnlyCollection<string>? capabilities = null)
    {
        _capabilities = capabilities;
        _value = value;
        _label = label;
        _changed = changed;
        _activeSampleRate = sampleRate;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalAlignment = VerticalAlignment.Top;

        var body = new StackPanel { Spacing = 10 };

        // Header toolbar: title + live meter pill, analyzer/scale pills, bypass, reset.
        _header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        _header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _header.RowDefinitions.Add(new() { Height = GridLength.Auto });
        _header.RowDefinitions.Add(new() { Height = GridLength.Auto });

        var titleGroup = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center };
        _plotTitle.VerticalAlignment = VerticalAlignment.Center;
        titleGroup.Children.Add(_plotTitle);

        _meterPill = new Border
        {
            CornerRadius = new(6),
            Padding = new(8, 2, 8, 2),
            VerticalAlignment = VerticalAlignment.Center,
            Visibility = Visibility.Collapsed,
            Child = _meterText,
        };
        titleGroup.Children.Add(_meterPill);
        _header.Children.Add(titleGroup);

        _analyzerButton = new Button
        {
            Content = "Spectrum · Before + after",
            Height = 28,
            Padding = new(8, 0, 8, 0),
            FontSize = 12,
            VerticalAlignment = VerticalAlignment.Center,
            Visibility = IsFrequencyPlot ? Visibility.Visible : Visibility.Collapsed,
        };
        AutomationProperties.SetName(_analyzerButton, "Spectrum analyzer mode");
        ToolTipService.SetToolTip(_analyzerButton, "Cycle live spectrum display (Pre+Post, Post, Pre, Off)");
        _analyzerButton.Click += (_, _) =>
        {
            _analyzerMode = (AnalyzerMode)(((int)_analyzerMode + 1) % 4);
            UpdateHeaderButtons();
            DrawLive();
        };
        _plotTools.Children.Add(_analyzerButton);

        _scaleButton = new Button
        {
            Content = "±18 dB",
            Height = 28,
            Padding = new(8, 0, 8, 0),
            FontSize = 12,
            VerticalAlignment = VerticalAlignment.Center,
            Visibility = IsEq ? Visibility.Visible : Visibility.Collapsed,
        };
        AutomationProperties.SetName(_scaleButton, "EQ display scale");
        ToolTipService.SetToolTip(_scaleButton, "Zoom EQ display range (±6, ±12, ±18, ±30 dB)");
        _scaleButton.Click += (_, _) =>
        {
            var idx = Array.IndexOf(EqRanges, _eqRangeDb);
            _eqRangeDb = EqRanges[(idx + 1) % EqRanges.Length];
            _eqRangePinned = true;
            UpdateHeaderButtons();
            Draw();
        };
        _plotTools.Children.Add(_scaleButton);
        _plotTools.Visibility = IsFrequencyPlot ? Visibility.Visible : Visibility.Collapsed;
        _header.Children.Add(_plotTools);
        Grid.SetColumn(_plotTools, 1);

        _mainActions.Children.Add(_enabled);
        var reset = new Button { Content = "Reset", Height = 28, Padding = new(10, 0, 10, 0), FontSize = 12, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(reset, $"Reset {label}");
        reset.Click += (_, _) => ResetEffect();
        _mainActions.Children.Add(reset);
        _header.Children.Add(_mainActions);
        Grid.SetColumn(_mainActions, 2);

        body.Children.Add(_header);

        // Layered interactive plot inside a clean glass frame.
        _spectrumLayer.Children.Add(_preSpecArea);
        _spectrumLayer.Children.Add(_preSpecLine);
        _spectrumLayer.Children.Add(_postSpecArea);
        _spectrumLayer.Children.Add(_postSpecLine);
        _liveLayer.Children.Add(_liveEqCurve);
        _liveLayer.Children.Add(_grTrack);
        _liveLayer.Children.Add(_grFill);
        _liveLayer.Children.Add(_grLabel);
        _liveLayer.Children.Add(_liveDynDot);
        _liveLayer.Children.Add(_limOutArea);
        _liveLayer.Children.Add(_limDrivenArea);
        _liveLayer.Children.Add(_limIdle);

        BuildPlotLayers();
        _limTag.Child = _limTagText;
        _limIdle.Style = TextStyles.Get(TextStyles.TertiaryCaption);
        _nodeLayer.Children.Add(_limCeiling);
        _nodeLayer.Children.Add(_limTag);
        _plot.Children.Add(_gridLayer);
        _plot.Children.Add(_spectrumLayer);
        _plot.Children.Add(_curveLayer);
        _plot.Children.Add(_liveLayer);
        _plot.Children.Add(_nodeLayer);
        _plot.Children.Add(_hoverLayer);

        _plotFrame = new Border
        {
            CornerRadius = new(12),
            BorderThickness = new(0),
            Child = _plot,
        };
        body.Children.Add(_plotFrame);
        body.Children.Add(_description);

        AutomationProperties.SetName(_enabled, $"{label} enabled");
        _enabled.Toggled += (_, _) => { if (!_updating) { Change(_value with { Enabled = _enabled.IsOn }); } };
        AutomationProperties.SetAutomationId(_plot, "EffectResponsePlot");
        AutomationProperties.SetAutomationId(_plotTitle, "EffectResponseTitle");

        _plot.SizeChanged += (_, _) => Draw();
        ActualThemeChanged += (_, _) => { UpdateThemeBrushes(); Draw(); };
        _plot.PointerPressed += OnPlotPointerPressed;
        _plot.PointerMoved += OnPlotPointerMoved;
        _plot.PointerReleased += OnPlotPointerReleased;
        _plot.PointerCaptureLost += (_, _) => { _dragging = false; _dragBand = -1; _dragDynamicRange = false; };
        _plot.PointerExited += (_, _) => { _hoverPos = null; if (_hoverBand != -1) { _hoverBand = -1; DrawNodes(); } DrawHover(); };
        _plot.PointerWheelChanged += OnPlotWheel;
        _plot.KeyDown += OnPlotKeyDown;

        _knobDeck = new Border
        {
            CornerRadius = new(12),
            BorderThickness = new(0),
            Padding = new(14, 12, 14, 12),
            Margin = new(0, 2, 0, 0),
            Child = _parameters,
        };
        BuildControls(body, value.Kind);

        SizeChanged += (_, e) =>
        {
            if (Math.Abs(e.NewSize.Width - e.PreviousSize.Width) > 0.5) { Reflow(); }
            FitPlot();
        };

        Content = body;
        UpdateThemeBrushes();
        UpdateHeaderButtons();
        Show(value);
    }

    public void SetHighContrast(bool highContrast)
    {
        _highContrast = highContrast;
        UpdateThemeBrushes();
        Draw();
    }

    /// <summary>Feeds live 30 Hz FFT spectra and per-stage / dynamic-EQ meters.</summary>
    public void SetAnalysis(AnalysisSnapshot? snapshot, int stageIndex)
    {
        _analysis = snapshot;
        _stageIndex = stageIndex;
        if (IsLevelHistory) { RecordLevels(snapshot, stageIndex); }
        DrawLive();
    }

    public void FitHeight(double viewport) { _viewport = viewport; FitPlot(); }

    private void FitPlot()
    {
        if (_viewport is not { } viewport || ActualHeight <= 0) { return; }
        var rest = ActualHeight - _plot.Height;
        var target = Math.Clamp(Math.Floor(viewport - rest), MinPlot, MaxPlot);
        if (Math.Abs(target - _plot.Height) > 2) { _plot.Height = target; }
    }

    public void SetSampleRate(double? sampleRate) { _activeSampleRate = sampleRate; Draw(); }

    public void Show(EffectConfig value)
    {
        _updating = true;
        try
        {
            _value = value;
            if (IsEq)
            {
                var bands = Bands(value);
                _band = bands.Count == 0 ? -1 : Math.Clamp(_band < 0 ? 0 : _band, 0, bands.Count - 1);
                if (!_eqRangePinned)
                {
                    var peakGain = bands.Where(b => b.HasGain).Select(b => Math.Abs(b.GainDb)).DefaultIfEmpty(0).Max();
                    var needed = peakGain > 18 ? 30 : 18;
                    if (needed > _eqRangeDb) { _eqRangeDb = needed; UpdateHeaderButtons(); }
                }
            }
            _enabled.IsOn = value.Enabled;
            foreach (var refresh in _refresh) { refresh(value); }
        }
        finally { _updating = false; }
        UpdateControlAccents();
        Draw();
    }

    private void Change(EffectConfig value)
    {
        Show(value);
        _changed(value);
    }

    private void ResetEffect()
    {
        _band = -1;
        _eqRangePinned = false;
        _eqRangeDb = 18;
        UpdateHeaderButtons();
        var fresh = _value.Kind switch
        {
            EffectKind.Equalizer => new EffectConfig { Kind = EffectKind.Equalizer, Enabled = _value.Enabled, FrequencyHz = 1000, Bands = [] },
            EffectKind.Compressor => new EffectConfig { Kind = EffectKind.Compressor, Enabled = _value.Enabled, ThresholdDb = -18 },
            _ => new EffectConfig { Kind = _value.Kind, Enabled = _value.Enabled },
        };
        Change(fresh);
    }

    // ---- Parameter builders ----------------------------------------------

    private void BuildControls(StackPanel body, EffectKind kind)
    {
        switch (kind)
        {
            case EffectKind.Gain:
                AddKnob("Gain", v => v.GainDb, -60, 24, 0.1, 0, false, true, FormatSignedDb, (v, n) => v with { GainDb = n }, TeLime);
                DeckHeader(StepPillBar("Quick level", (float[])[-12f, -6f, 0f, 6f, 12f],
                    s => s == 0 ? "0 dB" : $"{s:+0;-0} dB",
                    v => v.GainDb, (v, s) => v with { GainDb = s }, "Gain preset"));
                body.Children.Add(_knobDeck);
                break;

            case EffectKind.HighPass:
                AddKnob("Frequency", v => v.FrequencyHz, 20, 20000, 1, 80, true, false, FormatHzWithNote, (v, n) => v with { FrequencyHz = n }, TeLime);
                AddKnob("Resonance (Q)", v => v.Q, 0.1, 20, 0.01, 0.707, true, false, n => $"Q {n:0.##}", (v, n) => v with { Q = n }, TeOrange);
                DeckHeader(SlopeBar(v => v.SlopeDb, (v, s) => v with { SlopeDb = s }, "High-pass slope"));
                body.Children.Add(_knobDeck);
                break;

            case EffectKind.Equalizer:
                body.Children.Add(BandSection());
                var freq = AddKnob("Frequency", v => Band(v)?.FrequencyHz ?? 1000, 20, 20000, 1, 1000, true, false, FormatHzWithNote,
                    (v, n) => WithBand(v, _band, b => b with { FrequencyHz = n }));
                var gain = AddKnob("Gain", v => Band(v)?.GainDb ?? 0, -EqLimits.MaxGainDb, EqLimits.MaxGainDb, 0.1, 0, false, true, FormatSignedDb,
                    (v, n) => WithBand(v, _band, b => b with { GainDb = n }));
                var q = AddKnob("Q", v => Band(v)?.Q ?? 1, EqLimits.MinQ, EqLimits.MaxQ, 0.01, 1, true, false, n => $"{n:0.##}",
                    (v, n) => WithBand(v, _band, b => b with { Q = n }));
                var dynRange = AddKnob("Dyn range", v => Band(v)?.RangeDb ?? 0, -EqLimits.MaxRangeDb, EqLimits.MaxRangeDb, 0.1, 0, false, true,
                    n => Math.Abs(n) < 0.05 ? "Off" : FormatSignedDb(n),
                    (v, n) =>
                    {
                        if (Math.Abs(n) >= 0.1f) { _rememberedDynRange = n; }
                        return WithBand(v, _band, b => b with { RangeDb = n });
                    });
                var dynThresh = AddKnob("Dyn thresh", v => Band(v)?.ThresholdDb ?? -30, EqLimits.MinThresholdDb, 0, 0.5, -30, false, false, FormatDb,
                    (v, n) => WithBand(v, _band, b => b with { ThresholdDb = n }));
                body.Children.Add(_knobDeck);

                _refresh.Add(v =>
                {
                    var band = Band(v);
                    freq.IsEnabled = band is not null;
                    q.IsEnabled = band is not null;
                    gain.IsEnabled = band is { HasGain: true };
                    dynRange.IsEnabled = band is { CanBeDynamic: true };
                    dynThresh.IsEnabled = band is { IsDynamic: true };
                });
                break;

            case EffectKind.Gate:
                AddKnob("Threshold", v => v.ThresholdDb, -100, 0, 0.1, -45, false, false, FormatDb, (v, n) => v with { ThresholdDb = n }, TeLime);
                AddKnob("Floor", v => v.RangeDb, -100, 0, 0.5, -100, false, false, n => n <= -99.5 ? "-∞ dB" : FormatDb(n), (v, n) => v with { RangeDb = n }, TeOrange);
                AddKnob("Attack", v => v.AttackMs, 0.1, 200, 0.1, 10, true, false, FormatMs, (v, n) => v with { AttackMs = n }, TeCyan);
                AddKnob("Hold", v => v.HoldMs, 0, 2000, 1, 0, false, false, FormatMs, (v, n) => v with { HoldMs = n }, TeCyan);
                AddKnob("Release", v => v.ReleaseMs, 5, 2000, 1, 100, true, false, FormatMs, (v, n) => v with { ReleaseMs = n }, TeCyan);
                // Shown once the chain says the engine runs it; see SetVoiceCheck.
                DeckHeader(PillRow("Opens for", GateGuide.Modes.Select(mode =>
                    (mode.Name, (string?)mode.Hint, (Func<EffectConfig, EffectConfig>)(v => v with { VoiceAware = mode.VoiceAware }),
                     (Func<EffectConfig, bool>)(v => v.VoiceAware == mode.VoiceAware))).ToList(), "Gate opens for"));
                SetVoiceHeader(_value.VoiceAware);
                body.Children.Add(_knobDeck);
                break;

            case EffectKind.Compressor:
                // Voice levels sit between -60 and 0 dB; the engine accepts down to -100.
                AddKnob("Threshold", v => v.ThresholdDb, -60, 0, 0.1, -18, false, false, FormatDb, (v, n) => FollowMakeup(v, v with { ThresholdDb = n }), TeLime);
                AddKnob("Ratio", v => v.Ratio, 1, 20, 0.1, 3, true, false, n => n >= 19.95 ? "∞:1" : $"{n:0.#}:1", (v, n) => FollowMakeup(v, v with { Ratio = n }), TeOrange);
                AddKnob("Soft knee", v => v.KneeDb, 0, 24, 0.5, 0, false, false, n => n < 0.05 ? "Hard" : $"{n:0.#} dB", (v, n) => v with { KneeDb = n }, TeChalk);
                AddKnob("Attack", v => v.AttackMs, 0.1, 200, 0.1, 10, true, false, FormatMs, (v, n) => v with { AttackMs = n }, TeCyan);
                AddKnob("Release", v => v.ReleaseMs, 5, 2000, 1, 100, true, false, FormatMs, (v, n) => v with { ReleaseMs = n }, TeCyan);
                AddKnob("Makeup", v => v.GainDb, -12, 24, 0.1, 0, false, true, FormatSignedDb, (v, n) => v with { GainDb = n }, TeLime);
                AddKnob("Mix", v => v.Mix, 0, 100, 1, 100, false, false, n => n >= 99.5 ? "Wet" : n <= 0.5 ? "Dry" : $"{n:0}%", (v, n) => v with { Mix = n }, TeChalk);
                // A style sets the dynamics in one tap; Auto keeps speech at the level it went in at.
                // Mix gives parallel compression in one click; the Mix knob sets anything between.
                DeckHeaderLines(
                    [PillRow("Style", CompressorGuide.Styles.Select(style =>
                        (style.Name, (string?)style.Hint, (Func<EffectConfig, EffectConfig>)(v => CompressorGuide.Apply(v, style)),
                         (Func<EffectConfig, bool>)(v => ReferenceEquals(CompressorGuide.Match(v), style)))).ToList(), "Compressor style")],
                    [PillRow("Makeup", new (string, string?, Func<EffectConfig, EffectConfig>, Func<EffectConfig, bool>)[] { ("Auto", "Make up what the compressor takes off a speaking voice, so it stays as loud as it went in",
                        v => v with { GainDb = CompressorGuide.AutoMakeup(v) }, CompressorGuide.HasAutoMakeup) }, "Compressor makeup"),
                    StepPillBar("Mix", (float[])[0f, 25f, 50f, 75f, 100f],
                        s => s == 0 ? "Dry" : s == 100 ? "Wet" : $"{s:0}%",
                        v => v.Mix, (v, s) => v with { Mix = s }, "Compressor mix")]);
                body.Children.Add(_knobDeck);
                break;

            case EffectKind.Limiter:
                AddKnob("Loudness", v => v.GainDb, -12, 24, 0.1, 0, false, true, FormatSignedDb, (v, n) => v with { GainDb = n }, TeOrange);
                AddKnob("Max level", v => v.CeilingDb, -24, 0, 0.1, -1, false, false, FormatDb, (v, n) => v with { CeilingDb = n }, TeLime);
                AddKnob("Recovery", v => v.ReleaseMs, 5, 2000, 1, 100, true, false, FormatMs, (v, n) => v with { ReleaseMs = n }, TeCyan);
                DeckHeader(PillRow("Style", LimiterGuide.Styles.Select(style =>
                    (style.Name, (string?)style.Hint, (Func<EffectConfig, EffectConfig>)(v => LimiterGuide.Apply(v, style)),
                     (Func<EffectConfig, bool>)(v => ReferenceEquals(LimiterGuide.Match(v), style)))).ToList(), "Limiter style"));
                body.Children.Add(_knobDeck);
                break;

            case EffectKind.NoiseSuppression:
                AddKnob("Maximum reduction", v => v.RangeDb, -100, 0, 1, -100, false, false, n => n <= -99.5 ? "All" : $"{-n:0} dB", (v, n) => v with { RangeDb = n }, TeOrange);
                var strengthRow = PillRow("Strength", NoiseGuide.Strengths.Select(strength =>
                    (strength.Name, (string?)strength.Hint, (Func<EffectConfig, EffectConfig>)(v => v with { RangeDb = strength.RangeDb }),
                     (Func<EffectConfig, bool>)(v => Math.Abs(v.RangeDb - strength.RangeDb) < 0.5f))).ToList(), "Noise suppression strength");
                // Delay against removal is the user's call: the choice says what each side costs.
                var modes = NoiseGuide.ModesFor(_capabilities, _value);
                if (modes.Count > 0)
                {
                    DeckHeaderLines([strengthRow], [PillRow("Mode", modes.Select(mode =>
                        (mode.Name, (string?)mode.Hint, (Func<EffectConfig, EffectConfig>)mode.Apply,
                         (Func<EffectConfig, bool>)mode.Matches)).ToList(), "Noise suppression mode")]);
                }
                else
                {
                    DeckHeader(strengthRow);
                }
                body.Children.Add(_knobDeck);
                break;
        }
    }

    /// <summary>While makeup is on Auto, it follows threshold and ratio changes.</summary>
    private static EffectConfig FollowMakeup(EffectConfig before, EffectConfig after) =>
        before.GainDb > 0.05f && CompressorGuide.HasAutoMakeup(before) ? after with { GainDb = CompressorGuide.AutoMakeup(after) } : after;

    private ParameterControl AddKnob(
        string label,
        Func<EffectConfig, float> read,
        double min,
        double max,
        double step,
        double defaultValue,
        bool logarithmic,
        bool bipolar,
        Func<double, string> format,
        Func<EffectConfig, float, EffectConfig> update,
        Color? roleAccent = null)
    {
        var control = CreateParam(label, read, min, max, step, defaultValue, logarithmic, bipolar, format, update, ParameterVisual.Knob, roleAccent);
        var hint = label switch
        {
            "Q" => "Higher Q focuses the band on a narrower range of frequencies.",
            "Resonance (Q)" => "Higher Q adds emphasis near the cutoff frequency.",
            "Frequency" when _value.Kind == EffectKind.HighPass => "Reduces rumble below this frequency.",
            "Frequency" => "Chooses which part of the sound this band changes.",
            "Gain" when IsEq => "Boosts or cuts the selected frequencies.",
            "Gain" => "Raises or lowers the signal at this point in the chain.",
            "Dyn range" => "How far this band can move when the sound gets loud. Zero keeps it static.",
            "Dyn thresh" => "The level that triggers this band’s dynamic adjustment.",
            "Threshold" when _value.Kind == EffectKind.Gate => "How loud the input must be to open the level gate.",
            "Threshold" => "Compression turns down sounds above this level.",
            "Floor" => "How much quieter the signal gets when the gate closes.",
            "Hold" => "Keeps the gate open through short pauses.",
            "Attack" => "How quickly the effect responds when the signal rises.",
            "Release" or "Recovery" => "How quickly the effect lets go after the signal drops.",
            "Ratio" => "Higher ratios reduce loud peaks more.",
            "Soft knee" => "Higher values make compression start more gradually.",
            "Makeup" => "Restores volume after compression.",
            "Mix" => "Blend the original sound (dry) with the compressed sound (wet).",
            "Loudness" => "Boosts the signal before limiting peaks.",
            "Max level" => "The highest output level the limiter allows.",
            "Maximum reduction" => "Limits how much background noise can be turned down.",
            _ => null,
        };
        if (hint is not null) { control.Explain(hint); }
        _parameters.Children.Add(control);
        return control;
    }

    private ParameterControl CreateParam(
        string label,
        Func<EffectConfig, float> read,
        double min,
        double max,
        double step,
        double defaultValue,
        bool logarithmic,
        bool bipolar,
        Func<double, string> format,
        Func<EffectConfig, float, EffectConfig> update,
        ParameterVisual visual,
        Color? roleAccent)
    {
        var control = new ParameterControl(_label, label, min, max, step, defaultValue, logarithmic, bipolar, format,
            val => { if (!_updating) { Change(update(_value, (float)val)); } }, visual, roleAccent);
        _controls.Add(control);
        _refresh.Add(v => control.SetValue(read(v)));
        return control;
    }

    /// <summary>One captioned choice row for the knob deck header.</summary>
    private sealed record DeckRow(string Caption, FrameworkElement Control, string? Unit = null);

    /// <summary>A captioned segment row of quick values, lit while the effect matches one.</summary>
    private DeckRow StepPillBar(
        string caption,
        IReadOnlyList<float> values,
        Func<float, string> labelOf,
        Func<EffectConfig, float> read,
        Func<EffectConfig, float, EffectConfig> update,
        string automationPrefix,
        string? unit = null) =>
        PillRow(caption, values.Select(item =>
            (labelOf(item), (string?)null, (Func<EffectConfig, EffectConfig>)(v => update(v, item)),
             (Func<EffectConfig, bool>)(v => Math.Abs(read(v) - item) < 0.15f))).ToList(), automationPrefix, unit);

    /// <summary>
    /// A caption and a segment track, the same control as the EQ's shapes and
    /// Settings' choices. Each segment sets the effect one way and is lit while
    /// the effect matches it; none is lit for values set with the knobs.
    /// </summary>
    private DeckRow PillRow(
        string caption,
        IReadOnlyList<(string Label, string? Tip, Func<EffectConfig, EffectConfig> Apply, Func<EffectConfig, bool> IsOn)> items,
        string automationPrefix,
        string? unit = null)
    {
        var segments = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2 };
        var buttons = new List<(Func<EffectConfig, bool> IsOn, RadioButton Button)>();
        var group = $"{automationPrefix}{GetHashCode()}";
        foreach (var item in items)
        {
            var button = new RadioButton { Content = item.Label, GroupName = group, Style = TextStyles.Get("CompactSegmentStyle"), Padding = new(10, 5, 10, 5) };
            AutomationProperties.SetName(button, $"{automationPrefix} {item.Label}");
            if (item.Tip is { } tip) { ToolTipService.SetToolTip(button, tip); AutomationProperties.SetHelpText(button, tip); }
            var apply = item.Apply;
            button.Checked += (_, _) => { if (!_updating) { Change(apply(_value)); } };
            buttons.Add((item.IsOn, button));
            segments.Children.Add(button);
        }

        _refresh.Add(v =>
        {
            foreach (var (isOn, button) in buttons) { button.IsChecked = isOn(v); }
        });
        return new DeckRow(caption, Segments(segments, automationPrefix, automationPrefix.Replace(" ", string.Empty)), unit);
    }

    /// <summary>Cut filter slopes (6 to 48 dB/oct) as a segment row.</summary>
    private DeckRow SlopeBar(Func<EffectConfig, float> read, Func<EffectConfig, float, EffectConfig> update, string automationName) =>
        StepPillBar("Slope", EqLimits.Slopes, s => $"{s:0}", read, update, automationName, "dB/oct");

    /// <summary>
    /// Puts quick choices at the top of the knob panel, above a rule, so an
    /// effect's controls are one block: choices first, then the knobs.
    /// </summary>
    private void DeckHeader(params DeckRow[] parts) => DeckHeaderLines(parts);

    /// <summary>The choices above the knobs and the rule under them, once built.</summary>
    private (UIElement Header, UIElement Rule)? _deckHeader;

    /// <summary>Whether this gate offers "Voice only", and where its voice check comes from.</summary>
    private bool _voiceOffered;
    private GateGuide.VoiceCheck _voiceCheck = GateGuide.VoiceCheck.Own;

    /// <summary>
    /// The chain editor says whether the engine runs a voice-aware gate here,
    /// and whether noise suppression before the gate lends it its voice check.
    /// </summary>
    public void SetVoiceCheck(bool offered, GateGuide.VoiceCheck check)
    {
        if (_value.Kind != EffectKind.Gate || (_voiceOffered == offered && _voiceCheck == check)) { return; }
        _voiceOffered = offered;
        _voiceCheck = check;
        SetVoiceHeader(offered);
        Draw();
    }

    private void SetVoiceHeader(bool visible)
    {
        if (_deckHeader is not ({ } header, { } rule)) { return; }
        header.Visibility = rule.Visibility = visible ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>
    /// Lays out one or more choice lines above the knobs with a shared caption
    /// column when wide so segmented controls line up cleanly, and stacks captions
    /// above controls in narrow panes so labels never clip.
    /// </summary>
    private void DeckHeaderLines(params DeckRow[][] lines)
    {
        var header = new Grid { ColumnSpacing = 12, RowSpacing = 8 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });

        var entries = new List<(TextBlock Caption, FrameworkElement Controls, int Index)>();
        for (var i = 0; i < lines.Length; i++)
        {
            var line = lines[i];
            if (line.Length == 0) { continue; }
            header.RowDefinitions.Add(new() { Height = GridLength.Auto });
            header.RowDefinitions.Add(new() { Height = GridLength.Auto });

            var primary = line[0];
            var caption = TextStyles.Text(primary.Caption, TextStyles.SecondaryCaption);
            caption.VerticalAlignment = VerticalAlignment.Center;
            header.Children.Add(caption);
            Grid.SetRow(caption, i * 2);

            FrameworkElement WithUnit(DeckRow item)
            {
                if (item.Unit is null) { return item.Control; }
                var unit = TextStyles.Text(item.Unit, TextStyles.TertiaryCaption);
                unit.VerticalAlignment = VerticalAlignment.Center;
                return new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center, Children = { item.Control, unit } };
            }

            FrameworkElement controlHost;
            if (line.Length == 1)
            {
                controlHost = new ScrollViewer
                {
                    Content = WithUnit(primary),
                    HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
                    HorizontalScrollMode = ScrollMode.Auto,
                    VerticalScrollBarVisibility = ScrollBarVisibility.Disabled,
                    VerticalScrollMode = ScrollMode.Disabled,
                };
            }
            else
            {
                var flow = new FlowPanel { Spacing = 16, LineSpacing = 8 };
                flow.Children.Add(WithUnit(primary));
                for (var j = 1; j < line.Length; j++)
                {
                    var extra = line[j];
                    var extraCaption = TextStyles.Text(extra.Caption, TextStyles.SecondaryCaption);
                    extraCaption.VerticalAlignment = VerticalAlignment.Center;
                    flow.Children.Add(new StackPanel
                    {
                        Orientation = Orientation.Horizontal,
                        Spacing = 8,
                        VerticalAlignment = VerticalAlignment.Center,
                        Children = { extraCaption, WithUnit(extra) },
                    });
                }
                controlHost = flow;
            }

            header.Children.Add(controlHost);
            entries.Add((caption, controlHost, i));
        }

        var stacked = (bool?)null;
        _layoutDeckHeader = width =>
        {
            var next = width > 0 && width < 500;
            if (stacked == next) { return; }
            stacked = next;
            header.RowSpacing = next ? 4 : 8;
            foreach (var (caption, controls, index) in entries)
            {
                Grid.SetRow(caption, index * 2);
                Grid.SetColumn(caption, 0);
                Grid.SetColumnSpan(caption, next ? 2 : 1);
                caption.Margin = new(0, next && index > 0 ? 4 : 0, 0, 0);
                Grid.SetRow(controls, next ? index * 2 + 1 : index * 2);
                Grid.SetColumn(controls, next ? 0 : 1);
                Grid.SetColumnSpan(controls, next ? 2 : 1);
            }
        };
        _layoutDeckHeader(600);

        var rule = new Border { Style = TextStyles.Get("SettingsDividerStyle"), Margin = new(-14, 0, -14, 0) };
        _deckHeader = (header, rule);
        _knobDeck.Child = null;
        _knobDeck.Child = new StackPanel { Spacing = 10, Children = { header, rule, _parameters } };
    }

    private void Reflow()
    {
        using var timing = ResizeProbe.Time("EffectEditorView.Reflow");
        var width = ActualWidth;
        var count = _parameters.Children.Count;
        var inner = Math.Max(0, width - 28);
        var columns = count switch
        {
            <= 1 => 1,
            2 => inner >= 210 ? 2 : 1,
            3 => inner >= 310 ? 3 : 2,
            5 => inner >= 480 ? 5 : inner >= 300 ? 3 : 2,
            6 => inner >= 570 ? 6 : inner >= 300 ? 3 : 2,
            // Seven (the compressor): one row, or four over three, never one left alone.
            7 => inner >= 660 ? 7 : inner >= 390 ? 4 : 2,
            _ => Math.Max(1, Math.Min(count, (int)Math.Floor((inner + 8) / 108.0))),
        };
        _layoutDeckHeader?.Invoke(inner);
        _layoutBandBar?.Invoke(width);
        UpdateHeaderButtons();
        if (columns == _columns) { return; }
        _columns = columns;
        _parameters.ColumnDefinitions.Clear();
        _parameters.RowDefinitions.Clear();
        for (var c = 0; c < columns; c++) { _parameters.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) }); }
        for (var r = 0; r < (count + columns - 1) / columns; r++) { _parameters.RowDefinitions.Add(new() { Height = GridLength.Auto }); }
        for (var index = 0; index < count; index++)
        {
            Grid.SetRow((FrameworkElement)_parameters.Children[index], index / columns);
            Grid.SetColumn((FrameworkElement)_parameters.Children[index], index % columns);
        }
    }

    private bool? _narrowHeader;

    private void UpdateHeaderButtons()
    {
        var narrow = IsFrequencyPlot && ActualWidth > 0 && ActualWidth < 540;
        if (narrow != _narrowHeader)
        {
            _narrowHeader = narrow;
            Grid.SetRow(_plotTools, narrow ? 1 : 0);
            Grid.SetColumn(_plotTools, narrow ? 0 : 1);
            Grid.SetColumnSpan(_plotTools, narrow ? 3 : 1);
            _plotTools.HorizontalAlignment = narrow ? HorizontalAlignment.Left : HorizontalAlignment.Right;
        }

        var analyzer = _analyzerMode switch
        {
            AnalyzerMode.PrePost => "Spectrum · Before + after",
            AnalyzerMode.Post => "Spectrum · After",
            AnalyzerMode.Pre => "Spectrum · Before",
            _ => "Spectrum · Off",
        };
        if (_analyzerButton.Content as string != analyzer) { _analyzerButton.Content = analyzer; }
        var scale = EqRangeLabels[Array.IndexOf(EqRanges, _eqRangeDb) is var i and >= 0 ? i : 0];
        if (_scaleButton.Content as string != scale) { _scaleButton.Content = scale; }
    }

    private static readonly string[] EqRangeLabels = ["±6 dB", "±12 dB", "±18 dB", "±30 dB"];

    private void UpdateControlAccents()
    {
        Color? bandAccent = null;
        if (IsEq && _band >= 0 && !_highContrast)
        {
            bandAccent = BandColors[_band % BandColors.Length];
        }
        foreach (var control in _controls)
        {
            control.SetAppearance(_highContrast, bandAccent);
        }
    }

    // ---- Multi-band & Dynamic EQ controls --------------------------------

    private bool IsEq => _value.Kind == EffectKind.Equalizer;
    private bool IsLimiter => _value.Kind == EffectKind.Limiter;
    private bool IsDenoise => _value.Kind == EffectKind.NoiseSuppression;
    /// <summary>The limiter and noise suppression show your level over the last few seconds.</summary>
    private bool IsLevelHistory => IsLimiter || IsDenoise;
    private bool IsFilter => _value.Kind is EffectKind.HighPass or EffectKind.Equalizer;
    private bool IsFrequencyPlot => IsFilter || _value.Kind == EffectKind.Gain;

    private static IReadOnlyList<EqBand> Bands(EffectConfig value) =>
        value.Bands ?? value.EffectiveBands().Select(b => b with
        {
            GainDb = Math.Clamp(b.GainDb, -EqLimits.MaxGainDb, EqLimits.MaxGainDb),
            Q = Math.Clamp(b.Q, EqLimits.MinQ, EqLimits.MaxQ),
        }).ToArray();

    private EqBand? Band(EffectConfig value)
    {
        var bands = Bands(value);
        return _band >= 0 && _band < bands.Count ? bands[_band] : null;
    }

    private static EffectConfig WithBand(EffectConfig value, int index, Func<EqBand, EqBand> edit)
    {
        var bands = Bands(value).ToArray();
        if (index < 0 || index >= bands.Length) { return value; }
        bands[index] = edit(bands[index]);
        return value with { Bands = bands };
    }

    private void AddBand(double hz, double gainDb, EqShape shape = EqShape.Bell)
    {
        var bands = Bands(_value);
        if (bands.Count >= EqLimits.MaxBands) { return; }
        var band = new EqBand
        {
            Shape = shape,
            FrequencyHz = (float)Math.Round(Math.Clamp(hz, 20, 20000), hz < 1000 ? 1 : 0),
            GainDb = shape is EqShape.LowCut or EqShape.HighCut or EqShape.Notch or EqShape.BandPass
                ? 0
                : (float)Math.Round(Math.Clamp(gainDb, -EqLimits.MaxGainDb, EqLimits.MaxGainDb), 1),
            Q = shape is EqShape.LowCut or EqShape.HighCut or EqShape.TiltShelf ? 0.707f : 1f,
            SlopeDb = 12,
        };
        _band = bands.Count;
        Change(_value with { Bands = (EqBand[])[.. bands, band] });
    }

    private void AddBandInWidestGap()
    {
        var used = Bands(_value).Select(b => Math.Log10(b.FrequencyHz)).Append(Math.Log10(20)).Append(Math.Log10(MaxHz)).Order().ToArray();
        var (low, high) = used.Zip(used.Skip(1)).MaxBy(gap => gap.Second - gap.First);
        AddBand(Math.Pow(10, (low + high) / 2), 0);
    }

    private void RemoveBand(int index)
    {
        var bands = Bands(_value).ToList();
        if (index < 0 || index >= bands.Count) { return; }
        bands.RemoveAt(index);
        _band = Math.Min(index, bands.Count - 1);
        Change(_value with { Bands = bands });
    }

    /// <summary>A group of compact segments on the shared segment track, named for UI Automation.</summary>
    private static UserControl Segments(Panel row, string name, string automationId)
    {
        var holder = new UserControl
        {
            VerticalAlignment = VerticalAlignment.Center,
            Content = new Border
            {
                Style = TextStyles.Get("SegmentTrackStyle"),
                Child = row,
            },
        };
        AutomationProperties.SetName(holder, name);
        AutomationProperties.SetAutomationId(holder, automationId);
        return holder;
    }

    /// <summary>A 24 × 14 drawing of a shape's response, computed from the same filter maths as the graph.</summary>
    private static PointCollection MiniCurve(EqShape shape)
    {
        var (hz, gain, q) = shape switch
        {
            EqShape.LowShelf => (250.0, 9.0, 0.707),
            EqShape.HighShelf => (4000.0, 9.0, 0.707),
            EqShape.LowCut => (400.0, 0.0, 0.707),
            EqShape.HighCut => (2500.0, 0.0, 0.707),
            EqShape.Notch => (1000.0, 0.0, 2.0),
            EqShape.BandPass => (1000.0, 0.0, 1.0),
            EqShape.TiltShelf => (1000.0, 9.0, 0.707),
            _ => (1000.0, 9.0, 1.0),
        };
        const double maxDb = 12, minDb = -18;
        var points = new PointCollection();
        for (var i = 0; i <= 24; i++)
        {
            var f = 20 * Math.Pow(1000, i / 24.0);
            var db = Math.Clamp(EffectResponse.BandDb(shape, hz, gain, q, f, 48000, 24), minDb, maxDb);
            points.Add(new Point(i, 1 + (maxDb - db) / (maxDb - minDb) * 12));
        }
        return points;
    }

    private StackPanel BandSection()
    {
        var section = new StackPanel { Spacing = 8 };

        // Quick Pro-Q-style numbered band buttons that wrap cleanly when narrow.
        _bandPills = new FlowPanel { Spacing = 6, LineSpacing = 6 };
        section.Children.Add(_bandPills);

        // The selected band's own controls head the knob panel, so the band and
        // its knobs read as one unit: shape as a row of response-curve icons,
        // slope (cuts) or Dynamic, then power and delete. The pills pick the band.
        var shapeButtons = new List<(EqShape Shape, RadioButton Button, Polyline Curve)>();
        var shapeRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2 };
        foreach (var (shape, name) in Shapes)
        {
            var curve = new Polyline { Points = MiniCurve(shape), StrokeThickness = 1.6, StrokeLineJoin = PenLineJoin.Round, Width = 24, Height = 14 };
            var button = new RadioButton { Content = curve, GroupName = $"EqShape{GetHashCode()}", Style = TextStyles.Get("CompactSegmentStyle"), Padding = new(6, 6, 6, 6) };
            AutomationProperties.SetName(button, name);
            ToolTipService.SetToolTip(button, name);
            var chosen = shape;
            button.Checked += (_, _) => { if (!_updating) { Change(WithBand(_value, _band, b => b with { Shape = chosen })); } };
            shapeButtons.Add((shape, button, curve));
            shapeRow.Children.Add(button);
        }
        var shapePicker = Segments(shapeRow, $"{_label} band shape", "EqBandShape");

        var slopeButtons = new List<(float Slope, RadioButton Button)>();
        var slopeRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2 };
        foreach (var slope in EqLimits.Slopes)
        {
            var button = new RadioButton { Content = $"{slope:0}", GroupName = $"EqSlope{GetHashCode()}", Style = TextStyles.Get("CompactSegmentStyle"), Padding = new(8, 5, 8, 5) };
            AutomationProperties.SetName(button, $"{slope:0} dB/oct");
            ToolTipService.SetToolTip(button, $"{slope:0} dB per octave");
            var chosen = slope;
            button.Checked += (_, _) => { if (!_updating) { Change(WithBand(_value, _band, b => b with { SlopeDb = chosen })); } };
            slopeButtons.Add((slope, button));
            slopeRow.Children.Add(button);
        }
        var slopeUnit = TextStyles.Text("dB/oct", TextStyles.TertiaryCaption);
        slopeUnit.VerticalAlignment = VerticalAlignment.Center;
        var slopePicker = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center, Children = { Segments(slopeRow, $"{_label} band slope", "EqBandSlope"), slopeUnit } };

        // Static or Dynamic, on the same segment track as the shapes.
        var staticChoice = new RadioButton { Content = "Static", GroupName = $"EqDyn{GetHashCode()}", Style = TextStyles.Get("CompactSegmentStyle"), Padding = new(10, 5, 10, 5) };
        ToolTipService.SetToolTip(staticChoice, "The band always applies its gain");
        var dynamicChoice = new RadioButton { Content = "Dynamic", GroupName = $"EqDyn{GetHashCode()}", Style = TextStyles.Get("CompactSegmentStyle"), Padding = new(10, 5, 10, 5) };
        AutomationProperties.SetName(dynamicChoice, $"{_label} band dynamic EQ");
        ToolTipService.SetToolTip(dynamicChoice, "Move this band only when that part of your voice gets loud");
        var dynToggle = Segments(new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2, Children = { staticChoice, dynamicChoice } }, $"{_label} band mode", "EqBandMode");

        var powerIcon = new FontIcon { Glyph = "", FontSize = 13 };
        var bandOn = new Button { Content = powerIcon, Width = 30, Height = 30, Padding = new(0), VerticalAlignment = VerticalAlignment.Center, Style = TextStyles.Get("QuietButtonStyle") };
        AutomationProperties.SetName(bandOn, $"{_label} band enabled");
        var remove = new Button
        {
            Content = new FontIcon { Glyph = "", FontSize = 13 },
            Width = 30, Height = 30, Padding = new(0), VerticalAlignment = VerticalAlignment.Center,
            Style = TextStyles.Get("QuietButtonStyle"),
        };
        AutomationProperties.SetName(remove, $"Delete {_label} band");
        ToolTipService.SetToolTip(remove, "Delete band (Delete key)");
        var ends = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2, VerticalAlignment = VerticalAlignment.Center, Children = { bandOn, remove } };

        var extra = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, VerticalAlignment = VerticalAlignment.Center, Children = { slopePicker, dynToggle } };
        var header = new Grid { ColumnSpacing = 10, RowSpacing = 8 };
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        header.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        header.RowDefinitions.Add(new() { Height = GridLength.Auto });
        header.RowDefinitions.Add(new() { Height = GridLength.Auto });
        header.Children.Add(shapePicker);
        header.Children.Add(extra);
        header.Children.Add(ends); Grid.SetColumn(ends, 3);
        var rule = new Border { Style = TextStyles.Get("SettingsDividerStyle"), Margin = new(-14, 0, -14, 0) };

        // The knob panel becomes header, rule, knobs.
        _knobDeck.Child = null;
        _knobDeck.Child = new StackPanel { Spacing = 10, Children = { header, rule, _parameters } };

        var bandBarTier = -1;
        _layoutBandBar = width =>
        {
            // Wide: one row. Narrow: the shapes, then slope or mode with power and delete.
            var tier = width >= 600 ? 0 : 1;
            if (tier == bandBarTier) { return; }
            bandBarTier = tier;
            Grid.SetRow(extra, tier == 0 ? 0 : 1);
            Grid.SetColumn(extra, tier == 0 ? 1 : 0);
            Grid.SetColumnSpan(extra, tier == 0 ? 1 : 3);
            Grid.SetRow(ends, tier == 0 ? 0 : 1);
            Grid.SetColumnSpan(shapePicker, tier == 0 ? 1 : 4);
        };
        _layoutBandBar(660);

        _refresh.Add(v =>
        {
            var bands = Bands(v);
            RebuildBandPills(bands);

            var band = Band(v);
            header.Visibility = rule.Visibility = band is null ? Visibility.Collapsed : Visibility.Visible;
            if (band is null) { return; }
            var color = BandColors[_band % BandColors.Length];
            var dark = ActualTheme != ElementTheme.Light;
            var (ink, _, _, _, _) = ThemeBrushes();
            var selectedInk = _highContrast ? ink : BrushOf(dark ? Color.FromArgb(255, 21, 32, 0) : Colors.White);
            var restInk = _highContrast ? ink : BrushOf(dark ? Color.FromArgb(255, 246, 248, 246) : Color.FromArgb(255, 24, 28, 25));
            foreach (var (shape, button, curve) in shapeButtons)
            {
                var selected = shape == band.Shape;
                button.IsChecked = selected;
                curve.Stroke = selected ? selectedInk : restInk;
            }

            slopePicker.Visibility = band.HasSlope ? Visibility.Visible : Visibility.Collapsed;
            var slope = EqLimits.Slopes.OrderBy(s => Math.Abs(s - band.SlopeDb)).First();
            foreach (var (value, button) in slopeButtons) { button.IsChecked = value == slope; }

            dynToggle.Visibility = band.CanBeDynamic ? Visibility.Visible : Visibility.Collapsed;
            dynamicChoice.IsChecked = band.IsDynamic;
            staticChoice.IsChecked = !band.IsDynamic;
            extra.Visibility = band.HasSlope || band.CanBeDynamic ? Visibility.Visible : Visibility.Collapsed;

            powerIcon.Foreground = band.Enabled ? new SolidColorBrush(color) : (Brush)Application.Current.Resources["TextFillColorTertiaryBrush"];
            ToolTipService.SetToolTip(bandOn, band.Enabled ? "Turn band off (Ctrl+click its point)" : "Turn band on (Ctrl+click its point)");
            AutomationProperties.SetItemStatus(bandOn, band.Enabled ? "On" : "Off");
        });

        void SetDynamic(bool dynamic)
        {
            if (_updating || Band(_value) is not { CanBeDynamic: true } band || band.IsDynamic == dynamic) { return; }
            var next = dynamic ? (_rememberedDynRange == 0 ? -6f : _rememberedDynRange) : 0f;
            Change(WithBand(_value, _band, b => b with { RangeDb = next }));
        }
        staticChoice.Checked += (_, _) => SetDynamic(false);
        dynamicChoice.Checked += (_, _) => SetDynamic(true);
        bandOn.Click += (_, _) => { if (!_updating) { Change(WithBand(_value, _band, b => b with { Enabled = !b.Enabled })); } };
        remove.Click += (_, _) => RemoveBand(_band);
        return section;
    }

    private void RebuildBandPills(IReadOnlyList<EqBand> bands)
    {
        if (_bandPills is null) { return; }
        var dark = ActualTheme != ElementTheme.Light;

        if (_pillWidgets.Count == 0)
        {
            for (var i = 0; i < EqLimits.MaxBands; i++)
            {
                var idx = i;
                var dot = new Ellipse { Width = 8, Height = 8, VerticalAlignment = VerticalAlignment.Center };
                var label = new TextBlock { FontSize = 11.5, VerticalAlignment = VerticalAlignment.Center };
                var content = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, Children = { dot, label } };
                var pill = new Button
                {
                    Content = content,
                    Height = 28,
                    Padding = new(10, 0, 10, 0),
                    CornerRadius = new(8),
                    BorderThickness = new(0),
                    Visibility = Visibility.Collapsed,
                };
                AutomationProperties.SetName(pill, $"Select band {i + 1}");
                pill.Click += (_, _) => { _band = idx; Show(_value); };
                pill.RightTapped += (_, e) =>
                {
                    _band = idx;
                    Show(_value);
                    BandMenu(idx).ShowAt(pill, e.GetPosition(pill));
                    e.Handled = true;
                };
                _pillWidgets.Add((pill, dot, label));
                _bandPills.Children.Add(pill);
            }

            _addPillButton = new Button
            {
                Content = new StackPanel
                {
                    Orientation = Orientation.Horizontal,
                    Spacing = 4,
                    Children =
                    {
                        new FontIcon { Glyph = "\uE710", FontSize = 11 },
                        new TextBlock { Text = "Add band", FontSize = 12 },
                    },
                },
                Height = 28,
                Padding = new(10, 0, 10, 0),
                CornerRadius = new(8),
                BorderThickness = new(0),
            };
            AutomationProperties.SetName(_addPillButton, $"Add {_label} band");
            _addPillButton.Click += (_, _) => AddBandInWidestGap();
            _bandPills.Children.Add(_addPillButton);
        }

        var selectedBackground = BrushOf(dark ? Color.FromArgb(255, 71, 77, 73) : Color.FromArgb(255, 213, 220, 212));
        for (var i = 0; i < _pillWidgets.Count; i++)
        {
            var (pill, dot, label) = _pillWidgets[i];
            if (i >= bands.Count)
            {
                pill.Visibility = Visibility.Collapsed;
                continue;
            }
            var band = bands[i];
            var selected = i == _band;
            var color = BandColors[i % BandColors.Length];
            pill.Visibility = Visibility.Visible;
            dot.Width = dot.Height = selected ? 9 : 7;
            dot.Fill = new SolidColorBrush(band.Enabled ? color : Color.FromArgb(90, color.R, color.G, color.B));
            label.Text = $"{i + 1} · {EffectResponse.FormatFrequency(band.FrequencyHz)}" + (band.IsDynamic ? " · D" : string.Empty);
            label.FontWeight = selected ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal;
            pill.BorderThickness = new(_highContrast && selected ? 1.5 : 0);
            pill.BorderBrush = _highContrast && selected ? BrushOf(dark ? Colors.White : Colors.Black) : null;
            if (selected && !_highContrast) { pill.Background = selectedBackground; }
            else { pill.ClearValue(Control.BackgroundProperty); }
            pill.Opacity = band.Enabled ? 1 : 0.55;
        }

        if (_addPillButton is not null)
        {
            _addPillButton.Visibility = bands.Count < EqLimits.MaxBands ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    // ---- Plot coordinates & interaction ----------------------------------

    private double MaxHz => Math.Min(20000, (_activeSampleRate ?? 48000) * 0.49);
    private double PlotWidth => Math.Max(40, _plot.ActualWidth - PlotLeft - PlotRight);
    private double PlotHeight => Math.Max(40, _plot.ActualHeight - PlotTop - PlotBottom);

    private (double MinDb, double MaxDb) PlotDbRange() =>
        IsEq ? (-_eqRangeDb, _eqRangeDb)
        : IsFrequencyPlot ? (_value.Kind == EffectKind.Gain ? (-60, 24) : (-24, 24))
        : IsLimiter ? (-42, 6)
        : IsDenoise ? (-90, 0)
        : (-60, 0);

    private double XFromNorm(double norm) => PlotLeft + Math.Clamp(norm, 0, 1) * PlotWidth;
    private double XFromHz(double hz) => XFromNorm(EffectResponse.ToSlider(Math.Clamp(hz, 20, MaxHz), 20, MaxHz, true));
    private double YFromDb(double db)
    {
        var (minDb, maxDb) = PlotDbRange();
        return PlotTop + (maxDb - Math.Clamp(db, minDb, maxDb)) / (maxDb - minDb) * PlotHeight;
    }

    private double NodeX(EqBand band) => XFromHz(band.FrequencyHz);
    private double NodeY(EqBand band)
    {
        var db = band.HasGain ? band.GainDb : EffectResponse.FrequencyDb(_value, band.FrequencyHz, _activeSampleRate ?? 48000);
        return YFromDb(db);
    }

    private (double Hz, double Db) PlotValue(Point point)
    {
        var x = Math.Clamp((point.X - PlotLeft) / PlotWidth, 0, 1);
        var y = Math.Clamp((point.Y - PlotTop) / PlotHeight, 0, 1);
        var (minDb, maxDb) = PlotDbRange();
        return (EffectResponse.FromSlider(x, 20, MaxHz, true), maxDb - y * (maxDb - minDb));
    }

    private int HitBand(Point point)
    {
        var bands = Bands(_value);
        int best = -1;
        double bestDistance = HitRadius;
        for (var i = bands.Count - 1; i >= 0; i--)
        {
            var distance = double.Hypot(point.X - NodeX(bands[i]), point.Y - NodeY(bands[i]));
            if (distance < bestDistance || (i == _band && distance <= bestDistance))
            {
                best = i;
                bestDistance = distance;
            }
        }
        return best;
    }

    private void OnPlotPointerPressed(object sender, PointerRoutedEventArgs e)
    {
        var point = e.GetCurrentPoint(_plot);
        _plot.Focus(FocusState.Pointer);
        if (IsEq)
        {
            PressEq(e, point);
            return;
        }
        // Noise suppression's view only shows what it removes; its knob sets the range.
        if (IsDenoise) { return; }
        if (!point.Properties.IsLeftButtonPressed) { return; }
        _dragging = _plot.CapturePointer(e.Pointer);
        _lastDragPos = point.Position;
        EditNonEqAt(point.Position, e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift));
        e.Handled = true;
    }

    private void OnPlotPointerMoved(object sender, PointerRoutedEventArgs e)
    {
        var pos = e.GetCurrentPoint(_plot).Position;
        _hoverPos = pos;
        if (_dragging)
        {
            if (IsEq) { DragEq(pos, e.KeyModifiers); }
            else { EditNonEqAt(pos, e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift)); }
            _lastDragPos = pos;
            e.Handled = true;
        }
        else if (IsEq)
        {
            var hit = HitBand(pos);
            if (hit != _hoverBand)
            {
                _hoverBand = hit;
                DrawNodes();
            }
        }
        DrawHover();
    }

    private void OnPlotPointerReleased(object sender, PointerRoutedEventArgs e)
    {
        _dragging = false;
        _dragBand = -1;
        _dragDynamicRange = false;
        _plot.ReleasePointerCapture(e.Pointer);
    }

    private void PressEq(PointerRoutedEventArgs e, PointerPoint point)
    {
        var pos = point.Position;
        var hit = HitBand(pos);

        if (point.Properties.IsRightButtonPressed)
        {
            if (hit >= 0)
            {
                _band = hit;
                Show(_value);
                BandMenu(hit).ShowAt(_plot, pos);
            }
            else if (Bands(_value).Count < EqLimits.MaxBands)
            {
                EmptyCanvasMenu(pos).ShowAt(_plot, pos);
            }
            e.Handled = true;
            return;
        }

        if (!point.Properties.IsLeftButtonPressed) { return; }

        var now = Environment.TickCount64;
        var doubleClick = now - _lastPressTicks < 420 && Math.Abs(pos.X - _lastPress.X) < 7 && Math.Abs(pos.Y - _lastPress.Y) < 7;
        _lastPressTicks = doubleClick ? 0 : now;
        _lastPress = pos;

        if (hit >= 0)
        {
            // Ctrl+click toggles band bypass (Pro-Q convention).
            if (e.KeyModifiers.HasFlag(VirtualKeyModifiers.Control))
            {
                _band = hit;
                Change(WithBand(_value, hit, b => b with { Enabled = !b.Enabled }));
                e.Handled = true;
                return;
            }
            // Double-click on a node resets its gain to 0 dB (or Q to 1 if gain is already 0).
            if (doubleClick)
            {
                _band = hit;
                var b = Bands(_value)[hit];
                if (b.HasGain && Math.Abs(b.GainDb) >= 0.05f)
                {
                    Change(WithBand(_value, hit, x => x with { GainDb = 0 }));
                }
                else
                {
                    Change(WithBand(_value, hit, x => x with { Q = x.HasSlope ? 0.707f : 1f }));
                }
                e.Handled = true;
                return;
            }
            if (hit != _band) { _band = hit; Show(_value); }
            _dragBand = hit;
            _dragDynamicRange = e.KeyModifiers.HasFlag(VirtualKeyModifiers.Menu) && Bands(_value)[hit].CanBeDynamic;
            _lastDragPos = pos;
            _dragging = _plot.CapturePointer(e.Pointer);
            e.Handled = true;
            return;
        }

        if (doubleClick && Bands(_value).Count < EqLimits.MaxBands)
        {
            var (hz, db) = PlotValue(pos);
            // Smart Pro-Q edge creation: bottom-left adds Low Cut, bottom-right adds High Cut.
            var shape = hz < 55 && db < -4 ? EqShape.LowCut
                : hz > MaxHz * 0.65 && db < -4 ? EqShape.HighCut
                : EqShape.Bell;
            AddBand(hz, db, shape);
            _dragBand = _band;
            _lastDragPos = pos;
            _dragging = _plot.CapturePointer(e.Pointer);
        }
        e.Handled = true;
    }

    private void DragEq(Point pos, VirtualKeyModifiers mods)
    {
        if (_dragBand < 0 || _dragBand >= Bands(_value).Count) { return; }
        var band = Bands(_value)[_dragBand];
        var fine = mods.HasFlag(VirtualKeyModifiers.Shift);

        if (_dragDynamicRange || mods.HasFlag(VirtualKeyModifiers.Menu))
        {
            if (!band.CanBeDynamic) { return; }
            var dy = pos.Y - _lastDragPos.Y;
            var (_, maxDb) = PlotDbRange();
            var dbPerPx = (2 * maxDb) / PlotHeight;
            var nextRange = Math.Clamp(band.RangeDb - dy * dbPerPx * (fine ? 0.2 : 1.0), -EqLimits.MaxRangeDb, EqLimits.MaxRangeDb);
            nextRange = Math.Round(nextRange, 1);
            if (Math.Abs(nextRange) >= 0.1) { _rememberedDynRange = (float)nextRange; }
            Change(WithBand(_value, _dragBand, b => b with { RangeDb = (float)nextRange }));
            return;
        }

        if (fine)
        {
            var dx = (pos.X - _lastDragPos.X) * 0.15;
            var dy = (pos.Y - _lastDragPos.Y) * 0.15;
            var xNorm = Math.Clamp(EffectResponse.ToSlider(band.FrequencyHz, 20, MaxHz, true) + dx / PlotWidth, 0, 1);
            var hz = EffectResponse.FromSlider(xNorm, 20, MaxHz, true);
            var (_, maxDb) = PlotDbRange();
            var db = Math.Clamp(band.GainDb - (dy / PlotHeight) * (2 * maxDb), -EqLimits.MaxGainDb, EqLimits.MaxGainDb);
            Change(WithBand(_value, _dragBand, b => b with
            {
                FrequencyHz = (float)Math.Round(hz, hz < 1000 ? 1 : 0),
                GainDb = b.HasGain ? (float)Math.Round(db, 1) : b.GainDb,
            }));
        }
        else
        {
            var (hz, db) = PlotValue(pos);
            Change(WithBand(_value, _dragBand, b => b with
            {
                FrequencyHz = (float)Math.Round(hz, hz < 1000 ? 1 : 0),
                GainDb = b.HasGain ? (float)Math.Round(Math.Clamp(db, -EqLimits.MaxGainDb, EqLimits.MaxGainDb), 1) : b.GainDb,
            }));
        }
    }

    private void EditNonEqAt(Point pos, bool fine)
    {
        if (_plot.ActualWidth <= 56) { return; }
        var x = Math.Clamp((pos.X - PlotLeft) / PlotWidth, 0, 1);
        var y = Math.Clamp((pos.Y - PlotTop) / PlotHeight, 0, 1);
        var dx = (pos.X - _lastDragPos.X) * 0.15;
        var dy = (pos.Y - _lastDragPos.Y) * 0.15;
        if (_value.Kind == EffectKind.HighPass)
        {
            var norm = fine ? Math.Clamp(EffectResponse.ToSlider(_value.FrequencyHz, 20, MaxHz, true) + dx / PlotWidth, 0, 1) : x;
            var hz = EffectResponse.FromSlider(norm, 20, MaxHz, true);
            Change(_value with { FrequencyHz = (float)Math.Round(hz, hz < 1000 ? 1 : 0) });
        }
        else if (_value.Kind == EffectKind.Gain)
        {
            var db = fine ? Math.Clamp(_value.GainDb - (dy / PlotHeight) * 84, -60, 24) : Math.Clamp(24 - y * 84, -60, 24);
            Change(_value with { GainDb = (float)Math.Round(db, 1) });
        }
        else if (_value.Kind == EffectKind.Limiter)
        {
            var (minDb, maxDb) = PlotDbRange();
            var db = fine ? Math.Clamp(_value.CeilingDb - (dy / PlotHeight) * (maxDb - minDb), -24, 0) : Math.Clamp(maxDb - y * (maxDb - minDb), -24, 0);
            Change(_value with { CeilingDb = (float)Math.Round(db, 1) });
        }
        else
        {
            var db = fine ? Math.Clamp(_value.ThresholdDb + (dx / PlotWidth) * 60, -100, 0) : Math.Clamp(-60 + x * 60, -100, 0);
            Change(_value with { ThresholdDb = (float)Math.Round(db, 1) });
        }
    }

    private void OnPlotWheel(object sender, PointerRoutedEventArgs e)
    {
        var point = e.GetCurrentPoint(_plot);
        var notches = point.Properties.MouseWheelDelta / 120.0;
        if (notches == 0) { return; }

        if (_value.Kind == EffectKind.HighPass)
        {
            if (e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift))
            {
                var idx = Array.FindIndex(EqLimits.Slopes, s => Math.Abs(s - _value.SlopeDb) < 0.5f);
                var next = EqLimits.Slopes[Math.Clamp((idx < 0 ? 1 : idx) + Math.Sign(notches), 0, EqLimits.Slopes.Length - 1)];
                Change(_value with { SlopeDb = next });
                e.Handled = true;
            }
            return;
        }

        if (!IsEq) { return; }
        // Only act over a band (or while dragging one), so normal pane scrolling still works elsewhere.
        var bandIdx = _dragBand >= 0 ? _dragBand : HitBand(point.Position);
        if (bandIdx < 0) { return; }
        _band = bandIdx;
        var band = Bands(_value)[bandIdx];

        if (e.KeyModifiers.HasFlag(VirtualKeyModifiers.Shift))
        {
            if (band.HasSlope)
            {
                var idx = Array.FindIndex(EqLimits.Slopes, s => Math.Abs(s - band.SlopeDb) < 0.5f);
                var next = EqLimits.Slopes[Math.Clamp((idx < 0 ? 1 : idx) + Math.Sign(notches), 0, EqLimits.Slopes.Length - 1)];
                Change(WithBand(_value, bandIdx, b => b with { SlopeDb = next }));
            }
            else if (band.CanBeDynamic)
            {
                var next = (float)Math.Clamp(Math.Round(band.RangeDb + Math.Sign(notches) * 1.0, 1), -EqLimits.MaxRangeDb, EqLimits.MaxRangeDb);
                if (Math.Abs(next) >= 0.1f) { _rememberedDynRange = next; }
                Change(WithBand(_value, bandIdx, b => b with { RangeDb = next }));
            }
            e.Handled = true;
            return;
        }

        var factor = Math.Pow(e.KeyModifiers.HasFlag(VirtualKeyModifiers.Control) ? 1.04 : 1.15, notches);
        Change(WithBand(_value, bandIdx, b => b with { Q = (float)Math.Clamp(Math.Round(b.Q * factor, 3), EqLimits.MinQ, EqLimits.MaxQ) }));
        e.Handled = true;
    }

    private void OnPlotKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (!IsEq || _band < 0 || Band(_value) is not { } band) { return; }
        if (e.Key is VirtualKey.Delete or VirtualKey.Back)
        {
            RemoveBand(_band);
            e.Handled = true;
            return;
        }
        var fine = (InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Shift) & Windows.UI.Core.CoreVirtualKeyStates.Down) != 0;
        switch (e.Key)
        {
            case VirtualKey.Left or VirtualKey.Right:
                var mult = e.Key == VirtualKey.Right ? (fine ? 1.01 : 1.05) : (fine ? 1 / 1.01 : 1 / 1.05);
                var hz = Math.Clamp(band.FrequencyHz * mult, 20, MaxHz);
                Change(WithBand(_value, _band, b => b with { FrequencyHz = (float)Math.Round(hz, hz < 1000 ? 1 : 0) }));
                e.Handled = true;
                break;
            case VirtualKey.Up or VirtualKey.Down when band.HasGain:
                var step = fine ? 0.1f : 0.5f;
                var nextGain = Math.Clamp(band.GainDb + (e.Key == VirtualKey.Up ? step : -step), -EqLimits.MaxGainDb, EqLimits.MaxGainDb);
                Change(WithBand(_value, _band, b => b with { GainDb = (float)Math.Round(nextGain, 1) }));
                e.Handled = true;
                break;
        }
    }

    private MenuFlyout BandMenu(int index)
    {
        var band = Bands(_value)[index];
        var menu = new MenuFlyout();
        foreach (var (shape, name) in Shapes)
        {
            var s = shape;
            var item = new RadioMenuFlyoutItem { Text = name, GroupName = "EqShape", IsChecked = band.Shape == s };
            item.Click += (_, _) => Change(WithBand(_value, index, b => b with { Shape = s }));
            menu.Items.Add(item);
        }
        if (band.HasSlope)
        {
            menu.Items.Add(new MenuFlyoutSeparator());
            var sub = new MenuFlyoutSubItem { Text = $"Slope ({band.SlopeDb:0} dB/oct)" };
            foreach (var slope in EqLimits.Slopes)
            {
                var sl = slope;
                var item = new RadioMenuFlyoutItem { Text = $"{sl:0} dB/oct", GroupName = "EqSlope", IsChecked = Math.Abs(band.SlopeDb - sl) < 0.5f };
                item.Click += (_, _) => Change(WithBand(_value, index, b => b with { SlopeDb = sl }));
                sub.Items.Add(item);
            }
            menu.Items.Add(sub);
        }
        if (band.CanBeDynamic)
        {
            menu.Items.Add(new MenuFlyoutSeparator());
            var dyn = new ToggleMenuFlyoutItem { Text = "Dynamic EQ", IsChecked = band.IsDynamic };
            dyn.Click += (_, _) => Change(WithBand(_value, index, b => b with { RangeDb = b.IsDynamic ? 0 : (_rememberedDynRange == 0 ? -6 : _rememberedDynRange) }));
            menu.Items.Add(dyn);
        }
        menu.Items.Add(new MenuFlyoutSeparator());
        var bypass = new ToggleMenuFlyoutItem { Text = "Bypass band", IsChecked = !band.Enabled };
        bypass.Click += (_, _) => Change(WithBand(_value, index, b => b with { Enabled = !b.Enabled }));
        menu.Items.Add(bypass);
        var remove = new MenuFlyoutItem { Text = "Delete band" };
        remove.Click += (_, _) => RemoveBand(index);
        menu.Items.Add(remove);
        return menu;
    }

    private MenuFlyout EmptyCanvasMenu(Point position)
    {
        var (hz, db) = PlotValue(position);
        var menu = new MenuFlyout();
        foreach (var (shape, name) in Shapes)
        {
            var s = shape;
            var item = new MenuFlyoutItem { Text = $"Add {name} at {EffectResponse.FormatFrequency(hz)}" };
            item.Click += (_, _) => AddBand(hz, db, s);
            menu.Items.Add(item);
        }
        return menu;
    }

    // ---- Drawing: theme, static layers, nodes, live 30 Hz layer ----------

    private (SolidColorBrush Ink, SolidColorBrush Accent, Color AccentColor, SolidColorBrush Grid, SolidColorBrush ZeroGrid) ThemeBrushes()
    {
        var dark = ActualTheme != ElementTheme.Light;
        var contrastInk = Application.Current.Resources["ProgressBarForeground"] as SolidColorBrush;
        var inkColor = _highContrast && contrastInk is { } contrast
            ? contrast.Color
            : dark ? Colors.White : Colors.Black;
        var accentColor = _highContrast
            ? inkColor
            : dark ? Color.FromArgb(255, 166, 255, 0) : Color.FromArgb(255, 63, 115, 0);
        var gridColor = dark ? Color.FromArgb(28, 255, 255, 255) : Color.FromArgb(26, 0, 0, 0);
        var zeroColor = dark ? Color.FromArgb(62, 255, 255, 255) : Color.FromArgb(54, 0, 0, 0);
        return (BrushOf(inkColor), BrushOf(accentColor), accentColor, BrushOf(gridColor), BrushOf(zeroColor));
    }

    private void UpdateThemeBrushes()
    {
        var dark = ActualTheme != ElementTheme.Light;
        // Pure black or white at low alpha: the panels shade the window's
        // tint without adding a hue of their own.
        _plotFrame.Background = new SolidColorBrush(_highContrast
            ? (dark ? Color.FromArgb(255, 0, 0, 0) : Color.FromArgb(255, 255, 255, 255))
            : dark ? Color.FromArgb(80, 0, 0, 0) : Color.FromArgb(110, 255, 255, 255));
        _plotFrame.BorderThickness = new(_highContrast ? 1 : 0);
        _plotFrame.BorderBrush = _highContrast
            ? new SolidColorBrush(dark ? Colors.White : Colors.Black)
            : null;
        _knobDeck.Background = new SolidColorBrush(_highContrast
            ? (dark ? Color.FromArgb(255, 0, 0, 0) : Color.FromArgb(255, 255, 255, 255))
            : dark ? Color.FromArgb(56, 0, 0, 0) : Color.FromArgb(84, 255, 255, 255));
        _knobDeck.BorderThickness = new(_highContrast ? 1 : 0);
        _knobDeck.BorderBrush = _highContrast
            ? new SolidColorBrush(dark ? Colors.White : Colors.Black)
            : null;
        if (IsEq)
        {
            _updating = true;
            try { foreach (var refresh in _refresh) { refresh(_value); } }
            finally { _updating = false; }
        }

        var (_, _, accentColor, _, _) = ThemeBrushes();
        _preSpecArea.Fill = new SolidColorBrush(dark ? Color.FromArgb(24, 210, 220, 215) : Color.FromArgb(22, 60, 70, 65));
        _preSpecLine.Stroke = new SolidColorBrush(dark ? Color.FromArgb(64, 210, 220, 215) : Color.FromArgb(56, 60, 70, 65));
        _postSpecArea.Fill = new SolidColorBrush(Color.FromArgb(dark ? (byte)34 : (byte)28, accentColor.R, accentColor.G, accentColor.B));
        _postSpecLine.Stroke = new SolidColorBrush(Color.FromArgb(dark ? (byte)128 : (byte)115, accentColor.R, accentColor.G, accentColor.B));
        _liveEqCurve.Stroke = new SolidColorBrush(accentColor);
        _grTrack.Fill = new SolidColorBrush(dark ? Color.FromArgb(32, 255, 255, 255) : Color.FromArgb(28, 0, 0, 0));
        _grFill.Fill = new SolidColorBrush(Color.FromArgb(255, 255, 138, 76));
        _grLabel.Foreground = new SolidColorBrush(Color.FromArgb(230, 255, 152, 92));
        _liveDynDot.Fill = new SolidColorBrush(accentColor);
        _liveDynDot.Stroke = new SolidColorBrush(dark ? Colors.Black : Colors.White);
        _meterPill.Background = new SolidColorBrush(dark ? Color.FromArgb(36, 255, 138, 76) : Color.FromArgb(28, 214, 92, 32));
        _meterText.Foreground = new SolidColorBrush(dark ? Color.FromArgb(255, 255, 178, 128) : Color.FromArgb(255, 168, 62, 12));
        UpdateControlAccents();
    }

    // ---- Retained plot visuals --------------------------------------------
    // Every plot element is created once, then only moved, restyled or hidden.
    // Clearing and re-adding the layers' children made each redraw create,
    // template and measure dozens of new elements; during a window resize that
    // is one redraw per frame, and it showed as flicker and dropped frames.

    /// <summary>Elements of one kind on one canvas, reused from draw to draw in the same order.</summary>
    private sealed class Pool<T>(Panel layer, Func<T> create) where T : FrameworkElement
    {
        private readonly List<T> _items = [];
        private int _used;
        public void Begin() => _used = 0;
        public T Next()
        {
            if (_used < _items.Count)
            {
                var item = _items[_used++];
                if (item.Visibility != Visibility.Visible) { item.Visibility = Visibility.Visible; }
                return item;
            }
            var created = create();
            _items.Add(created); layer.Children.Add(created); _used++;
            return created;
        }
        /// <summary>Hides the elements this draw did not use.</summary>
        public void End()
        {
            for (var i = _used; i < _items.Count; i++)
            {
                if (_items[i].Visibility != Visibility.Collapsed) { _items[i].Visibility = Visibility.Collapsed; }
            }
        }
    }

    private Pool<Line> _gridLines = null!;
    private Pool<TextBlock> _gridLabels = null!;
    private Pool<Line> _dynamicLines = null!;
    private Pool<Ellipse> _halos = null!;
    private Pool<Ellipse> _nodes = null!;
    private Pool<TextBlock> _nodeNumbers = null!;
    private Pool<Line> _liveBars = null!;
    private Pool<Ellipse> _liveDots = null!;
    private readonly Polygon _bandArea = new() { StrokeThickness = 1, IsHitTestVisible = false };
    private readonly Polyline _bandRange = new() { StrokeThickness = 1.25, IsHitTestVisible = false, StrokeDashArray = [4, 3] };
    private readonly Polyline _responseCurve = new() { StrokeThickness = 2, IsHitTestVisible = false };
    private readonly TextBlock _badgeText = new() { IsHitTestVisible = false };
    private readonly Border _badge = new() { CornerRadius = new(5), Padding = new(6, 2, 6, 2), BorderThickness = new(1), IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly TextBlock _hoverText = new() { IsHitTestVisible = false, Visibility = Visibility.Collapsed };
    private readonly Dictionary<Color, SolidColorBrush> _brushes = [];
    // Plot frequencies as sin²(πf/fs), computed once per sample rate and plot range.
    private double[] _staticPhi = [], _livePhi = [];
    private (double Rate, double MaxHz) _staticPhiKey, _livePhiKey;
    private readonly double[] _curveDb = new double[StaticSteps + 1];
    private const int StaticSteps = 240, LiveSteps = 160;

    private void BuildPlotLayers()
    {
        Canvas Sub(Canvas layer) { var canvas = new Canvas { IsHitTestVisible = false }; layer.Children.Add(canvas); return canvas; }
        var gridLines = Sub(_gridLayer);
        var gridLabels = Sub(_gridLayer);
        _gridLines = new(gridLines, () => new Line { IsHitTestVisible = false });
        _gridLabels = new(gridLabels, () => new TextBlock { Style = TextStyles.Get(TextStyles.TertiaryCaption), IsHitTestVisible = false });
        _curveLayer.Children.Add(_bandArea);
        _curveLayer.Children.Add(_bandRange);
        _curveLayer.Children.Add(_responseCurve);
        _dynamicLines = new(Sub(_nodeLayer), () => new Line { IsHitTestVisible = false });
        _halos = new(Sub(_nodeLayer), () => new Ellipse { StrokeThickness = 1, IsHitTestVisible = false });
        _nodes = new(Sub(_nodeLayer), () => new Ellipse { Width = NodeRadius * 2, Height = NodeRadius * 2, IsHitTestVisible = false });
        _nodeNumbers = new(Sub(_nodeLayer), () => new TextBlock
        {
            FontSize = 11, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold, IsHitTestVisible = false,
            Width = NodeRadius * 2, TextAlignment = TextAlignment.Center,
        });
        _badgeText.Style = TextStyles.Get(TextStyles.Caption);
        _badge.Child = _badgeText;
        _nodeLayer.Children.Add(_badge);
        _hoverText.Style = TextStyles.Get(TextStyles.TertiaryCaption);
        _hoverLayer.Children.Add(_hoverText);
        _liveBars = new(Sub(_liveLayer), () => new Line { StrokeThickness = 3.5, IsHitTestVisible = false });
        _liveDots = new(Sub(_liveLayer), () => new Ellipse { Width = 7, Height = 7, IsHitTestVisible = false });
    }

    /// <summary>One brush per color, so restyling an element with an unchanged color changes nothing.</summary>
    private SolidColorBrush BrushOf(Color color)
    {
        if (!_brushes.TryGetValue(color, out var brush)) { _brushes[color] = brush = new SolidColorBrush(color); }
        return brush;
    }

    private static void SetText(TextBlock block, string text) { if (!string.Equals(block.Text, text, StringComparison.Ordinal)) { block.Text = text; } }

    private static void Place(UIElement element, double left, double top)
    {
        if (Canvas.GetLeft(element) != left) { Canvas.SetLeft(element, left); }
        if (Canvas.GetTop(element) != top) { Canvas.SetTop(element, top); }
    }

    private static readonly double[][] Dashes = [[], [4, 4], [3, 3], [2, 4], [2, 2]];

    /// <summary>Sets a line; <paramref name="dash"/> indexes <see cref="Dashes"/> (0 = solid).</summary>
    private static void SetLine(Line line, double x1, double y1, double x2, double y2, Brush brush, double thickness, int dash = 0)
    {
        line.X1 = x1; line.Y1 = y1; line.X2 = x2; line.Y2 = y2;
        if (!ReferenceEquals(line.Stroke, brush)) { line.Stroke = brush; }
        line.StrokeThickness = thickness;
        if ((line.Tag as int? ?? 0) != dash)
        {
            line.Tag = dash;
            line.StrokeDashArray = dash == 0 ? null : [.. Dashes[dash]];
        }
    }

    private static void SetVisible(UIElement element, bool visible)
    {
        var visibility = visible ? Visibility.Visible : Visibility.Collapsed;
        if (element.Visibility != visibility) { element.Visibility = visibility; }
    }

    private ReadOnlySpan<double> Phi(ref double[] grid, ref (double Rate, double MaxHz) key, int steps, double rate)
    {
        if (grid.Length != steps + 1 || key != (rate, MaxHz))
        {
            grid = new double[steps + 1];
            EffectResponse.BuildPhiGrid(20, MaxHz, rate, grid);
            key = (rate, MaxHz);
        }
        return grid;
    }

    private PointCollection CurvePoints(ReadOnlySpan<double> db, Point? first = null, Point? last = null)
    {
        var points = new PointCollection();
        if (first is { } start) { points.Add(start); }
        var steps = db.Length - 1;
        var (min, max) = PlotDbRange();
        var scale = PlotHeight / (max - min);
        var step = PlotWidth / steps;
        Span<PlotReduction.Sample> samples = stackalloc PlotReduction.Sample[db.Length];
        for (var i = 0; i <= steps; i++)
        {
            samples[i] = new(PlotLeft + i * step, PlotTop + (max - Math.Clamp(db[i], min, max)) * scale);
        }
        var count = PlotReduction.Reduce(samples);
        foreach (var sample in samples[..count]) { points.Add(new(sample.X, sample.Y)); }
        if (last is { } end) { points.Add(end); }
        return points;
    }

    private void Draw()
    {
        if (_plot.ActualWidth <= 56) { return; }
        using var timing = ResizeProbe.Time("EffectEditorView.Draw");
        DrawGridAndStaticCurve();
        DrawNodes();
        DrawLive();
        DrawHover();
    }

    private void DrawGridAndStaticCurve()
    {
        var width = _plot.ActualWidth;
        var (ink, accent, _, grid, zeroGrid) = ThemeBrushes();
        _gridLines.Begin(); _gridLabels.Begin();

        void AddLine(double x1, double y1, double x2, double y2, Brush brush, double thickness = 1, int dash = 0) =>
            SetLine(_gridLines.Next(), x1, y1, x2, y2, brush, thickness, dash);

        void AddYLabel(string text, double y)
        {
            var tb = _gridLabels.Next();
            SetText(tb, text);
            Place(tb, 4, y - 8);
        }

        void AddXLabel(string text, double x, double y)
        {
            var tb = _gridLabels.Next();
            SetText(tb, text);
            // Measuring a label whose text did not change reuses its last result.
            tb.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            var w = tb.DesiredSize.Width;
            Place(tb, Math.Clamp(x - w / 2, PlotLeft - 4, Math.Max(PlotLeft, width - w - 2)), y);
        }

        // Horizontal dB gridlines.
        int[] gridDb = IsEq
            ? _eqRangeDb switch
            {
                6 => [-6, -3, 0, 3, 6],
                12 => [-12, -6, 0, 6, 12],
                18 => [-18, -9, 0, 9, 18],
                _ => [-30, -15, 0, 15, 30],
            }
            : IsFrequencyPlot
                ? (_value.Kind == EffectKind.Gain ? [-60, -30, 0, 24] : [-24, -12, 0, 12, 24])
                : IsLimiter ? [-36, -24, -12, 0] : IsDenoise ? [-80, -60, -40, -20, 0] : [-60, -40, -20, 0];

        foreach (var db in gridDb)
        {
            var y = YFromDb(db);
            var zero = db == 0 && (IsFrequencyPlot || IsLimiter);
            AddLine(PlotLeft, y, width - PlotRight, y, zero ? zeroGrid : grid, zero ? 1.25 : 1);
            AddYLabel(IsFrequencyPlot && db > 0 ? $"+{db}" : db.ToString(), y);
        }

        string title, description;
        if (IsLevelHistory)
        {
            AddXLabel($"{LimiterSeconds:0} s ago", PlotLeft + 16, PlotTop + PlotHeight + 5);
            AddXLabel("now", width - PlotRight - 10, PlotTop + PlotHeight + 5);
            title = $"Your level · last {LimiterSeconds:0} seconds";
            description = IsDenoise
                ? NoiseGuide.Describe(_value)
                : LimiterGuide.Describe(_value) + " Orange is what gets held down. Drag the line to set the max level.";
        }
        else if (IsFrequencyPlot)
        {
            int[] freqLines = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000];
            double lastLabelRight = -100;
            foreach (var hz in freqLines)
            {
                if (hz > MaxHz) { continue; }
                var x = XFromHz(hz);
                var major = hz is 20 or 100 or 1000 or 10000;
                AddLine(x, PlotTop, x, PlotTop + PlotHeight, grid, major ? 1 : 0.65);
                if (x - lastLabelRight >= 34)
                {
                    AddXLabel(hz >= 1000 ? $"{hz / 1000}k" : hz.ToString(), x, PlotTop + PlotHeight + 5);
                    lastLabelRight = x + 16;
                }
            }
            title = $"Frequency response · {(_activeSampleRate is null ? "preview " : "")}{(_activeSampleRate ?? 48000) / 1000:0.#} kHz";
            description = IsEq
                ? "Double-click to add a band, drag a point to move it. The info button lists every gesture."
                : _value.Kind == EffectKind.HighPass
                    ? "Drag the curve to set the cutoff. Your voice before and after is shown behind it."
                    : "Drag the line to set the gain. Your voice before and after is shown behind it.";
        }
        else
        {
            for (var db = -60; db <= 0; db += 20)
            {
                var x = XFromNorm((db + 60) / 60.0);
                AddLine(x, PlotTop, x, PlotTop + PlotHeight, grid);
                AddXLabel(db.ToString(), x, PlotTop + PlotHeight + 5);
            }
            // 1:1 unity reference diagonal.
            AddLine(PlotLeft, YFromDb(-60), XFromNorm(1), YFromDb(0), zeroGrid, 1, 1);

            // Guide lines for threshold / ceiling / gate hysteresis.
            if (_value.Kind is EffectKind.Compressor or EffectKind.Gate)
            {
                var tx = XFromNorm(Math.Clamp((_value.ThresholdDb + 60) / 60.0, 0, 1));
                AddLine(tx, PlotTop, tx, PlotTop + PlotHeight, zeroGrid, 1, 2);
                if (_value.Kind == EffectKind.Gate)
                {
                    var closeX = XFromNorm(Math.Clamp((_value.ThresholdDb - 6 + 60) / 60.0, 0, 1));
                    AddLine(closeX, PlotTop, closeX, PlotTop + PlotHeight, grid, 1, 3);
                }
            }
            else if (_value.Kind == EffectKind.Limiter)
            {
                var cy = YFromDb(_value.CeilingDb);
                AddLine(PlotLeft, cy, XFromNorm(1), cy, zeroGrid, 1, 2);
            }

            title = "Level in → level out";
            description = _value.Kind switch
            {
                EffectKind.Gate => EffectHelp.DescribeGate(_value) + GateGuide.Describe(_value, _voiceCheck),
                EffectKind.Compressor => EffectHelp.DescribeCompressor(_value),
                _ => "Drive pushes peaks into the ceiling. Drag vertically to set ceiling.",
            };
        }
        SetText(_plotTitle, title);
        SetText(_description, description);
        _gridLines.End(); _gridLabels.End();

        // Static response curves.
        var rate = _activeSampleRate ?? 48000;
        var curve = _curveDb.AsSpan();
        var showBand = false;
        var showRange = false;
        if (IsEq && Band(_value) is { Enabled: true } selected)
        {
            // The selected band's shaded contribution and, for a dynamic band, the envelope it can reach.
            var phi = Phi(ref _staticPhi, ref _staticPhiKey, StaticSteps, rate);
            var color = _highContrast ? ink.Color : BandColors[_band % BandColors.Length];
            EffectResponse.EvaluateBandCurve(selected, phi, rate, curve);
            _bandArea.Points = CurvePoints(curve, new(XFromNorm(0), YFromDb(0)), new(XFromNorm(1), YFromDb(0)));
            _bandArea.Fill = BrushOf(Color.FromArgb(44, color.R, color.G, color.B));
            _bandArea.Stroke = BrushOf(Color.FromArgb(145, color.R, color.G, color.B));
            showBand = true;
            if (selected.IsDynamic)
            {
                EffectResponse.EvaluateBandCurve(selected, phi, rate, curve, selected.RangeDb);
                _bandRange.Points = CurvePoints(curve);
                _bandRange.Stroke = BrushOf(Color.FromArgb(165, color.R, color.G, color.B));
                showRange = true;
            }
        }
        SetVisible(_bandArea, showBand);
        SetVisible(_bandRange, showRange);

        if (IsFrequencyPlot)
        {
            EffectResponse.EvaluateFrequencyCurve(_value, Phi(ref _staticPhi, ref _staticPhiKey, StaticSteps, rate), rate, curve);
        }
        else
        {
            for (var i = 0; i <= StaticSteps; i++) { curve[i] = EffectResponse.SteadyOutputDb(_value, -60 + 60 * (i / (double)StaticSteps)); }
        }
        var hasDynamic = IsEq && Bands(_value).Any(b => b.Enabled && b.IsDynamic);
        _responseCurve.Points = CurvePoints(curve);
        if (!ReferenceEquals(_responseCurve.Stroke, accent)) { _responseCurve.Stroke = accent; }
        _responseCurve.Opacity = _value.Enabled ? (hasDynamic ? 0.65 : 1) : 0.4;
        SetVisible(_responseCurve, !IsLevelHistory);
        DrawLimiterCeiling(ink);

        var name = $"{_label} {(_value.Enabled ? "response" : "bypassed response")}";
        if (AutomationProperties.GetName(_plot) != name) { AutomationProperties.SetName(_plot, name); }
    }

    private void DrawNodes()
    {
        _dynamicLines.Begin(); _halos.Begin(); _nodes.Begin(); _nodeNumbers.Begin();
        var showBadge = false;
        if (IsEq && _plot.ActualWidth > 56)
        {
            var (ink, _, _, _, _) = ThemeBrushes();
            var bands = Bands(_value);
            for (var i = 0; i < bands.Count; i++)
            {
                var band = bands[i];
                var color = _highContrast ? ink.Color : BandColors[i % BandColors.Length];
                var x = NodeX(band);
                var y = NodeY(band);
                var selected = i == _band;
                var hovered = i == _hoverBand;

                // Dynamic range indicator line from static node to target range.
                if (band.Enabled && band.IsDynamic)
                {
                    var targetY = YFromDb(band.GainDb + band.RangeDb);
                    SetLine(_dynamicLines.Next(), x, y, x, targetY, BrushOf(Color.FromArgb(180, color.R, color.G, color.B)), 2, 4);
                    SetLine(_dynamicLines.Next(), x - 4, targetY, x + 4, targetY, BrushOf(color), 2);
                }

                if (selected || hovered)
                {
                    var haloRadius = NodeRadius + (selected ? 5 : 4);
                    var halo = _halos.Next();
                    halo.Width = halo.Height = haloRadius * 2;
                    halo.Fill = BrushOf(Color.FromArgb(selected ? (byte)42 : (byte)28, color.R, color.G, color.B));
                    halo.Stroke = BrushOf(Color.FromArgb(selected ? (byte)160 : (byte)96, color.R, color.G, color.B));
                    Place(halo, x - haloRadius, y - haloRadius);
                }

                var node = _nodes.Next();
                node.Fill = BrushOf(band.Enabled ? color : Color.FromArgb(65, color.R, color.G, color.B));
                node.Stroke = selected ? ink : BrushOf(Color.FromArgb(175, 0, 0, 0));
                node.StrokeThickness = selected ? 2.25 : 1;
                node.Opacity = _value.Enabled ? 1 : 0.45;
                Place(node, x - NodeRadius, y - NodeRadius);

                var num = _nodeNumbers.Next();
                SetText(num, NodeNumbers[Math.Min(i, NodeNumbers.Length - 1)]);
                num.Foreground = BrushOf(band.Enabled && !_highContrast ? Colors.Black : ink.Color);
                Place(num, x - NodeRadius, y - NodeRadius + 1);
            }

            if (Band(_value) is { } current)
            {
                var info = $"{EffectResponse.FormatFrequency(current.FrequencyHz)} ({EffectResponse.NoteName(current.FrequencyHz)})"
                    + (current.HasGain ? $" · {FormatSignedDb(current.GainDb)}" : "")
                    + (current.HasSlope ? $" · {current.SlopeDb:0} dB/oct" : $" · Q {current.Q:0.##}")
                    + (current.IsDynamic ? $" · Dyn {FormatSignedDb(current.RangeDb)}" : "");
                var light = ActualTheme == ElementTheme.Light;
                _badge.Background = BrushOf(!light ? Color.FromArgb(185, 16, 18, 16) : Color.FromArgb(210, 248, 248, 244));
                _badge.BorderBrush = BrushOf(!light ? Color.FromArgb(40, 255, 255, 255) : Color.FromArgb(30, 0, 0, 0));
                SetText(_badgeText, info);
                _badge.Visibility = Visibility.Visible;
                _badge.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
                var bw = _badge.DesiredSize.Width;
                var bh = _badge.DesiredSize.Height;
                var bx = Math.Clamp(NodeX(current) + NodeRadius + 8, PlotLeft + 2, Math.Max(PlotLeft + 2, _plot.ActualWidth - PlotRight - bw - 4));
                var by = Math.Clamp(NodeY(current) - bh - 6, PlotTop + 2, Math.Max(PlotTop + 2, PlotTop + PlotHeight - bh - 2));
                Place(_badge, bx, by);
                showBadge = true;
            }
        }
        SetVisible(_badge, showBadge);
        _dynamicLines.End(); _halos.End(); _nodes.End(); _nodeNumbers.End();
    }

    private static readonly string[] NodeNumbers = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

    private void DrawHover()
    {
        if (_hoverPos is not { } pos || _plot.ActualWidth <= 56
            || pos.X < PlotLeft || pos.X > _plot.ActualWidth - PlotRight || pos.Y < PlotTop || pos.Y > PlotTop + PlotHeight)
        {
            SetVisible(_hoverText, false);
            return;
        }

        var (hz, db) = PlotValue(pos);
        var text = IsLevelHistory ? $"{db:0.#} dB" : IsFrequencyPlot
            ? $"{EffectResponse.FormatFrequency(hz)} ({EffectResponse.NoteName(hz)}) · {FormatSignedDb(db)}"
            : $"In {(-60 + ((pos.X - PlotLeft) / PlotWidth) * 60):0.#} dB · Out {db:0.#} dB";
        SetText(_hoverText, text);
        SetVisible(_hoverText, true);
        _hoverText.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        Place(_hoverText, Math.Max(PlotLeft + 4, _plot.ActualWidth - PlotRight - _hoverText.DesiredSize.Width - 6), PlotTop + 2);
    }

    private void DrawLive()
    {
        _liveBars.Begin(); _liveDots.Begin();
        try { DrawLiveLayers(); }
        finally { _liveBars.End(); _liveDots.End(); }
    }

    private void DrawLiveLayers()
    {
        if (_plot.ActualWidth <= 56 || _analysis is not { Live: true } snap)
        {
            _preSpecArea.Visibility = _preSpecLine.Visibility = Visibility.Collapsed;
            _postSpecArea.Visibility = _postSpecLine.Visibility = Visibility.Collapsed;
            _liveEqCurve.Visibility = Visibility.Collapsed;
            _liveDynDot.Visibility = _grTrack.Visibility = _grFill.Visibility = _grLabel.Visibility = Visibility.Collapsed;
            _meterPill.Visibility = Visibility.Collapsed;
            SetVisible(_limDrivenArea, false); SetVisible(_limOutArea, false);
            ShowLimiterIdle(IsLevelHistory);
            return;
        }
        ShowLimiterIdle(false);

        if (IsFrequencyPlot)
        {
            DrawLiveSpectrum(snap);
            DrawLiveDynamicEq(snap);
            _liveDynDot.Visibility = _grTrack.Visibility = _grFill.Visibility = _grLabel.Visibility = Visibility.Collapsed;
            _meterPill.Visibility = Visibility.Collapsed;
        }
        else
        {
            _preSpecArea.Visibility = _preSpecLine.Visibility = Visibility.Collapsed;
            _postSpecArea.Visibility = _postSpecLine.Visibility = Visibility.Collapsed;
            _liveEqCurve.Visibility = Visibility.Collapsed;
            if (IsLevelHistory) { DrawLiveLevels(snap); }
            else { DrawLiveDynamics(snap); }
        }
    }

    private void DrawLiveSpectrum(AnalysisSnapshot snap)
    {
        var showPre = _analyzerMode is AnalyzerMode.PrePost or AnalyzerMode.Pre;
        var showPost = _analyzerMode is AnalyzerMode.PrePost or AnalyzerMode.Post;
        _preSpecArea.Visibility = _preSpecLine.Visibility = showPre ? Visibility.Visible : Visibility.Collapsed;
        _postSpecArea.Visibility = _postSpecLine.Visibility = showPost ? Visibility.Visible : Visibility.Collapsed;
        if (!showPre && !showPost) { return; }

        const double specFloor = -90.0, specCeil = 0.0;
        var plotHeight = PlotHeight;
        var plotWidth = PlotWidth;
        var maxHz = MaxHz;
        var bottomY = PlotTop + plotHeight;

        void FillCurve(float[] bins, Polygon area, Polyline line)
        {
            var linePts = new PointCollection();
            var areaPts = new PointCollection { new(PlotLeft, bottomY) };
            Span<PlotReduction.Sample> samples = stackalloc PlotReduction.Sample[AnalysisSnapshot.Bins / 2 + 1];
            var count = 0;
            // Stride by 2 (128 points) plus the final bin so the fill reaches MaxHz cleanly.
            for (var i = 0; i < AnalysisSnapshot.Bins; i = i + 2 < AnalysisSnapshot.Bins ? i + 2 : (i == AnalysisSnapshot.Bins - 1 ? AnalysisSnapshot.Bins : AnalysisSnapshot.Bins - 1))
            {
                var hz = AnalysisSnapshot.BinFrequency(i);
                if (hz > maxHz) { break; }
                var x = PlotLeft + plotWidth * EffectResponse.ToSlider(hz, 20, maxHz, true);
                var normY = Math.Clamp((bins[i] - specFloor) / (specCeil - specFloor), 0, 1);
                samples[count++] = new(x, bottomY - normY * plotHeight);
            }
            count = PlotReduction.Reduce(samples[..count]);
            foreach (var sample in samples[..count])
            {
                var pt = new Point(sample.X, sample.Y);
                linePts.Add(pt);
                areaPts.Add(pt);
            }
            if (count > 0)
            {
                areaPts.Add(new(samples[count - 1].X, bottomY));
            }
            line.Points = linePts;
            area.Points = areaPts;
        }

        if (showPre) { FillCurve(snap.Input, _preSpecArea, _preSpecLine); }
        if (showPost) { FillCurve(snap.Output, _postSpecArea, _postSpecLine); }
    }

    private void DrawLiveDynamicEq(AnalysisSnapshot snap)
    {
        if (!IsEq || !_value.Enabled || _stageIndex < 0 || _stageIndex >= AnalysisSnapshot.Stages)
        {
            _liveEqCurve.Visibility = Visibility.Collapsed;
            return;
        }
        var bands = Bands(_value);
        var hasDynamic = bands.Any(b => b.Enabled && b.IsDynamic);
        if (!hasDynamic)
        {
            _liveEqCurve.Visibility = Visibility.Collapsed;
            return;
        }

        var deltas = snap.BandDeltaDb.AsSpan(_stageIndex * AnalysisSnapshot.Bands, AnalysisSnapshot.Bands);
        var rate = _activeSampleRate ?? (snap.SampleRate > 0 ? snap.SampleRate : 48000);
        var db = _curveDb.AsSpan(0, LiveSteps + 1);
        EffectResponse.EvaluateFrequencyCurve(_value, Phi(ref _livePhi, ref _livePhiKey, LiveSteps, rate), rate, db, deltas);
        _liveEqCurve.Points = CurvePoints(db);
        _liveEqCurve.Visibility = Visibility.Visible;

        for (var i = 0; i < bands.Count && i < AnalysisSnapshot.Bands; i++)
        {
            var band = bands[i];
            if (!band.Enabled || !band.IsDynamic) { continue; }
            var delta = deltas[i];
            if (Math.Abs(delta) < 0.05f) { continue; }
            var brush = BrushOf(BandColors[i % BandColors.Length]);
            var x = NodeX(band);
            var y0 = YFromDb(band.GainDb);
            var y1 = YFromDb(band.GainDb + delta);
            SetLine(_liveBars.Next(), x, y0, x, y1, brush, 3.5);
            var dot = _liveDots.Next();
            if (!ReferenceEquals(dot.Fill, brush)) { dot.Fill = brush; }
            Place(dot, x - 3.5, y1 - 3.5);
        }
    }

    private void DrawLiveDynamics(AnalysisSnapshot snap)
    {
        if (_stageIndex < 0 || _stageIndex >= AnalysisSnapshot.Stages)
        {
            _liveDynDot.Visibility = _grTrack.Visibility = _grFill.Visibility = _grLabel.Visibility = Visibility.Collapsed;
            _meterPill.Visibility = Visibility.Collapsed;
            return;
        }

        var inputDb = snap.StageInputDb[_stageIndex];
        var reductionDb = snap.StageReductionDb[_stageIndex]; // 0 or negative.

        // Live input ball along the transfer curve.
        if (inputDb > -60.5f)
        {
            var clampedIn = Math.Clamp(inputDb, -60, 0);
            var outDb = EffectResponse.SteadyOutputDb(_value, clampedIn);
            var x = XFromNorm((clampedIn + 60) / 60.0);
            var y = YFromDb(outDb);
            Canvas.SetLeft(_liveDynDot, x - _liveDynDot.Width / 2);
            Canvas.SetTop(_liveDynDot, y - _liveDynDot.Height / 2);
            _liveDynDot.Visibility = Visibility.Visible;
        }
        else
        {
            _liveDynDot.Visibility = Visibility.Collapsed;
        }

        // Gain reduction vertical meter along the right edge of the plot.
        var grX = _plot.ActualWidth - PlotRight - 10;
        Canvas.SetLeft(_grTrack, grX);
        Canvas.SetTop(_grTrack, PlotTop + 4);
        _grTrack.Height = Math.Max(20, PlotHeight - 8);
        _grTrack.Visibility = Visibility.Visible;

        var grFraction = Math.Clamp(-reductionDb / 24.0, 0, 1);
        var grHeight = grFraction * _grTrack.Height;
        Canvas.SetLeft(_grFill, grX);
        Canvas.SetTop(_grFill, PlotTop + 4);
        _grFill.Height = grHeight;
        _grFill.Visibility = grHeight > 0.5 ? Visibility.Visible : Visibility.Collapsed;

        // Header live meter pill.
        if (_value.Kind == EffectKind.Gate)
        {
            var closed = reductionDb <= -0.5f;
            _meterText.Text = closed ? $"Gate closed · {reductionDb:0.#} dB" : "Gate open";
            _meterPill.Visibility = Visibility.Visible;
        }
        else if (reductionDb <= -0.1f)
        {
            _meterText.Text = $"Reducing by {Math.Abs(reductionDb):0.#} dB";
            _meterPill.Visibility = Visibility.Visible;
        }
        else
        {
            _meterPill.Visibility = Visibility.Collapsed;
        }
    }

    private void RecordLevels(AnalysisSnapshot? snap, int stage)
    {
        if (snap is not { Live: true } || stage < 0 || stage >= AnalysisSnapshot.Stages) { _limCount = 0; return; }
        var input = snap.StageInputDb[stage];
        float driven, output;
        if (IsDenoise)
        {
            // What goes in, and what is left once the noise is taken away.
            driven = input;
            output = _value.Enabled ? input + snap.StageReductionDb[stage] : input;
        }
        else
        {
            driven = _value.Enabled ? input + _value.GainDb : input;
            // A peak limiter's output never goes over its ceiling.
            output = _value.Enabled ? Math.Min(driven, _value.CeilingDb) : driven;
        }
        var (floor, _) = PlotDbRange();
        _limDriven[_limHead] = (float)Math.Max(driven, floor);
        _limOut[_limHead] = (float)Math.Max(output, floor);
        _limHead = (_limHead + 1) % LimiterHistory;
        _limCount = Math.Min(_limCount + 1, LimiterHistory);
    }

    private void DrawLimiterCeiling(SolidColorBrush ink)
    {
        SetVisible(_limCeiling, IsLimiter);
        SetVisible(_limTag, IsLimiter);
        if (!IsLimiter) { return; }
        var y = YFromDb(_value.CeilingDb);
        SetLine(_limCeiling, PlotLeft, y, _plot.ActualWidth - PlotRight, y, ink, 2, _value.Enabled ? 0 : 1);
        SetText(_limTagText, $"Max {_value.CeilingDb:0.#} dB");
        if (!ReferenceEquals(_limTagText.Foreground, ink)) { _limTagText.Foreground = ink; }
        var light = ActualTheme == ElementTheme.Light;
        _limTag.Background = BrushOf(_highContrast ? (light ? Colors.White : Colors.Black) : !light ? Color.FromArgb(215, 16, 18, 16) : Color.FromArgb(225, 248, 248, 244));
        _limTag.BorderBrush = ink;
        _limTag.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        var size = _limTag.DesiredSize;
        Place(_limTag, Math.Max(PlotLeft + 2, _plot.ActualWidth - PlotRight - size.Width - 4), Math.Max(PlotTop, y - size.Height - 3));
    }

    private void ShowLimiterIdle(bool show)
    {
        SetVisible(_limIdle, show);
        if (!show) { return; }
        _limIdle.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        Place(_limIdle, PlotLeft + (PlotWidth - _limIdle.DesiredSize.Width) / 2, PlotTop + PlotHeight * 0.72);
    }

    private void DrawLiveLevels(AnalysisSnapshot snap)
    {
        _liveDynDot.Visibility = _grTrack.Visibility = _grFill.Visibility = _grLabel.Visibility = Visibility.Collapsed;
        var reduction = _stageIndex is >= 0 and < AnalysisSnapshot.Stages ? snap.StageReductionDb[_stageIndex] : 0;
        SetText(_meterText, IsDenoise ? NoiseGuide.Removing(_value.Enabled, reduction) : LimiterGuide.Holding(_value.Enabled ? reduction : 0));
        _meterPill.Visibility = Visibility.Visible;
        if (_limCount < 2)
        {
            SetVisible(_limDrivenArea, false); SetVisible(_limOutArea, false);
            return;
        }
        var (ink, accent, accentColor, _, _) = ThemeBrushes();
        var bottom = PlotTop + PlotHeight;
        var right = _plot.ActualWidth - PlotRight;
        var step = PlotWidth / (LimiterHistory - 1);
        var first = right - (_limCount - 1) * step;
        int At(int i) => (_limHead - _limCount + i + LimiterHistory) % LimiterHistory;
        PointCollection Area(float[] values)
        {
            var points = new PointCollection { new(first, bottom) };
            for (var i = 0; i < _limCount; i++) { points.Add(new(first + i * step, YFromDb(values[At(i)]))); }
            points.Add(new(right, bottom));
            return points;
        }
        // Only what was taken away: the band from the output up to the level that went in.
        var band = new PointCollection();
        for (var i = 0; i < _limCount; i++) { band.Add(new(first + i * step, YFromDb(_limDriven[At(i)]))); }
        for (var i = _limCount - 1; i >= 0; i--) { band.Add(new(first + i * step, YFromDb(_limOut[At(i)]))); }
        var held = _highContrast ? ink.Color : TeOrange;
        _limDrivenArea.Points = band;
        _limDrivenArea.Fill = BrushOf(Color.FromArgb(200, held.R, held.G, held.B));
        _limOutArea.Points = Area(_limOut);
        _limOutArea.Fill = BrushOf(Color.FromArgb(_highContrast ? (byte)0 : (byte)90, accentColor.R, accentColor.G, accentColor.B));
        if (!ReferenceEquals(_limOutArea.Stroke, accent)) { _limOutArea.Stroke = accent; }
        SetVisible(_limDrivenArea, true); SetVisible(_limOutArea, true);
    }

    private static string FormatDb(double n) => $"{n:0.#} dB";
    private static string FormatSignedDb(double n) => $"{n:+0.#;-0.#;0} dB";
    private static string FormatMs(double n) => n < 10 ? $"{n:0.#} ms" : $"{n:0} ms";
    private static string FormatHzWithNote(double hz) => $"{EffectResponse.FormatFrequency(hz)} · {EffectResponse.NoteName(hz)}";
}
