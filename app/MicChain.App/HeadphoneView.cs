using MicChain.EngineClient;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;

namespace MicChain.App;

internal sealed class HeadphoneView : UserControl
{
    public ChainEditor Editor { get; } = new(headphones: true);
    private readonly Button _routing = new() { Content = "Routing" };
    private readonly TextBlock _status = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly Action<HeadphoneConfiguration> _configure;
    private HeadphoneSettings? _settings;
    private DeviceList _devices = new([]);

    public HeadphoneView(Action<MixerPage> choose, Action<HeadphoneConfiguration> configure)
    {
        _configure = configure;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        AutomationProperties.SetName(_routing, "Headphone routing");
        AutomationProperties.SetLiveSetting(_status, AutomationLiveSetting.Polite);
        var flyout = new Flyout();
        flyout.Opening += (_, _) => { if (_settings is { } settings) { flyout.Content = RoutingForm(settings, flyout); } };
        _routing.Flyout = flyout;
        var header = MixerPages.Header(MixerPages.Switcher(MixerPage.Headphones, choose), _routing);
        var root = new Grid { RowSpacing = 4 };
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = GridLength.Auto });
        root.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        root.Children.Add(header);
        root.Children.Add(_status); Grid.SetRow(_status, 1);
        root.Children.Add(Editor); Grid.SetRow(Editor, 2);
        Content = root;
    }

    public void ShowDevices(DeviceList devices) => _devices = devices;

    public void ShowState(AudioState? state, bool connected)
    {
        _settings = state?.Settings.Headphones;
        Editor.ActiveSampleRate = state?.Headphones?.Streams?.SampleRate;
        _status.Text = !connected ? "Connect to the audio engine to use headphones."
            : _settings is null ? "Update and restart the yap engine to use headphones."
            : state?.Headphones?.Error ?? (state?.Headphones?.Streams is { } path
                ? $"{path.Capture.DeviceName} → {path.Render.DeviceName}"
                : _settings.SourceDeviceId is null || _settings.OutputDeviceId is null
                    ? "Open Routing to choose a playback source and your headphones."
                    : "Headphone processing is off.");
    }

    public void SetControlsEnabled(bool enabled) =>
        _routing.IsEnabled = Editor.IsEnabled = enabled && _settings is not null;

    private StackPanel RoutingForm(HeadphoneSettings settings, Flyout flyout)
    {
        var body = new StackPanel { Spacing = 10, Width = 240 };
        body.Children.Add(TextStyles.Text("Send Windows or app audio to a spare virtual cable. Choose its playback endpoint as the source and your headphones as the output.", TextStyles.SecondaryCaption, wrap: true));
        var source = Picker("Playback source", settings.SourceDeviceId, settings.SourceDeviceName);
        var output = Picker("Headphone output", settings.OutputDeviceId, settings.OutputDeviceName);
        AutomationProperties.SetAutomationId(source, "HeadphoneSource");
        AutomationProperties.SetAutomationId(output, "HeadphoneOutput");
        var gain = new NumberBox { Header = "Output gain (dB)", Minimum = -60, Maximum = 24, Value = settings.GainDb,
            SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact };
        var enabled = new ToggleSwitch { Header = "Headphone processing", IsOn = settings.Enabled };
        AutomationProperties.SetAutomationId(enabled, "HeadphoneEnabled");
        var apply = new Button { Content = "Apply", HorizontalAlignment = HorizontalAlignment.Right };
        AutomationProperties.SetAutomationId(apply, "ApplyHeadphoneRouting");
        body.Children.Add(source); body.Children.Add(output); body.Children.Add(gain);
        body.Children.Add(enabled); body.Children.Add(apply);
        apply.Click += (_, _) =>
        {
            var configuration = new HeadphoneConfiguration(enabled.IsOn, (source.SelectedItem as DeviceChoice)?.Id,
                (output.SelectedItem as DeviceChoice)?.Id, double.IsFinite(gain.Value) ? (float)gain.Value : settings.GainDb);
            flyout.Hide();
            _configure(configuration);
        };
        return body;
    }

    private ComboBox Picker(string label, string? id, string? savedName)
    {
        var choices = _devices.Devices.Where(d => d.Flow == DataFlow.Render).OrderBy(d => d.Name)
            .Select(d => new DeviceChoice(d.Id, d.Name)).ToList();
        if (id is not null && choices.All(d => d.Id != id)) { choices.Add(new(id, AudioNotices.Unavailable(savedName))); }
        return new ComboBox { Header = label, HorizontalAlignment = HorizontalAlignment.Stretch,
            PlaceholderText = "Choose a device", DisplayMemberPath = nameof(DeviceChoice.Name), ItemsSource = choices,
            SelectedItem = choices.FirstOrDefault(d => d.Id == id) };
    }
}
