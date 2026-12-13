using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

/// <summary>Only the visible overview consumes the headphone analyzer.
/// The two spectra are before and after processing, not left and right.</summary>
internal sealed class PlaybackOverview : UserControl
{
    private readonly TextBlock _status = TextStyles.Text("", TextStyles.Subtitle, wrap: true);
    private readonly TextBlock _source = TextStyles.Text("", TextStyles.Body, wrap: true);
    private readonly TextBlock _destination = TextStyles.Text("", TextStyles.Body, wrap: true);
    private readonly TextBlock _effects = TextStyles.Text("", TextStyles.BodyStrong, wrap: true);
    private readonly TextBlock _signal = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly ProgressBar _before = new() { Maximum = 60 };
    private readonly ProgressBar _after = new() { Maximum = 60 };
    private bool _running;
    private DateTime _lastSignal;
    public Button Devices { get; } = new() { Content = "Choose playback devices", HorizontalAlignment = HorizontalAlignment.Center };

    public PlaybackOverview()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        var body = new StackPanel { Spacing = 14, VerticalAlignment = VerticalAlignment.Center, MaxWidth = 460 };
        body.Children.Add(new FontIcon { Glyph = "", FontSize = 74, Style = TextStyles.Get("EffectIconStyle") });
        _status.TextAlignment = TextAlignment.Center;
        body.Children.Add(_status);
        var route = new StackPanel { Spacing = 8 };
        route.Children.Add(TextStyles.Text("FROM  ·  WINDOWS AND APPS", TextStyles.SecondaryCaption));
        route.Children.Add(_source);
        route.Children.Add(_before);
        route.Children.Add(_effects);
        route.Children.Add(_after);
        route.Children.Add(TextStyles.Text("TO  ·  HEADPHONES", TextStyles.SecondaryCaption));
        route.Children.Add(_destination);
        body.Children.Add(TextStyles.Card(route));
        _signal.TextAlignment = TextAlignment.Center;
        body.Children.Add(_signal);
        body.Children.Add(Devices);
        var note = TextStyles.Text("These effects change your playback only. Your microphone stays the same.", TextStyles.SecondaryCaption, wrap: true);
        note.TextAlignment = TextAlignment.Center;
        body.Children.Add(note);
        Content = new ScrollViewer { Content = body, HorizontalScrollMode = ScrollMode.Disabled, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(_before, "Playback before effects");
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(_after, "Playback after effects");
    }

    public void Update(HeadphoneGuidance guide, HeadphoneSettings? settings, bool allowed)
    {
        _running = guide.Stage == HeadphoneStage.Running;
        _status.Text = guide.Stage switch
        {
            HeadphoneStage.NotSetUp => "Set up your headphones",
            HeadphoneStage.Off => "Headphone processing is off",
            HeadphoneStage.Running when guide.Tone == HeadphoneTone.Caution => "Only selected apps use yap",
            HeadphoneStage.Running => "Headphone processing is on",
            HeadphoneStage.Starting => "Starting playback…",
            _ => "Check your playback devices",
        };
        _source.Text = settings?.SourceDeviceName ?? "Choose a spare virtual cable";
        _destination.Text = settings?.OutputDeviceName ?? "Choose your listening device";
        _effects.Text = settings?.Chain.Bypassed == true ? "↓   Effects bypassed"
            : $"↓   {settings?.Chain.Effects.Count(e => e.Enabled) ?? 0} playback effects enabled";
        Devices.IsEnabled = allowed;
        if (!_running) { ShowSignal(null); }
        else if (_lastSignal == default) { _signal.Text = "Play music or a game to check this route."; }
    }

    public void ShowSignal(AnalysisSnapshot? sample)
    {
        static int Activity(float[] spectrum)
        {
            float peak = -60;
            foreach (var db in spectrum) { if (db > peak) { peak = db; } }
            return (int)Math.Clamp(peak + 60, 0, 60);
        }

        var input = 0;
        var output = 0;
        if (_running && sample is not null)
        {
            input = Activity(sample.Input);
            output = Activity(sample.Output);
        }
        if (_before.Value != input) { _before.Value = input; }
        if (_after.Value != output) { _after.Value = output; }
        if (!_running || sample is null) { _lastSignal = default; }
        else if (input > 0) { _lastSignal = DateTime.UtcNow; }
        var text = !_running ? "Check the playback route before listening."
            : DateTime.UtcNow - _lastSignal > TimeSpan.FromSeconds(2) ? "Waiting for sound. Play something through the selected cable."
            : "Playback reaches yap. Check that you can hear it on your headphones.";
        if (_signal.Text != text) { _signal.Text = text; }
    }
}
