using Microsoft.UI.Xaml;
using Microsoft.Windows.AppLifecycle;
using Microsoft.UI.Windowing;

namespace MicChain.App;

public partial class App : Application
{
    private Window? _window;

    public App()
    {
        UnhandledException += (_, e) => LogCrash(e.Exception);
        try
        {
            InitializeComponent();
        }
        catch (Exception ex)
        {
            LogCrash(ex);
            throw;
        }
    }

    // Reuse the native templates, including their keyboard focus, transitions,
    // automation and high contrast resources. Only the two colour themes change.
    private void ConfigureButtonResources()
    {
        var clear = new Microsoft.UI.Xaml.Media.SolidColorBrush(Microsoft.UI.Colors.Transparent);
        foreach (var theme in new[] { "Default", "Light" })
        {
            var palette = (ResourceDictionary)Resources.ThemeDictionaries[theme];
            palette["ButtonBorderThemeThickness"] = new Thickness(0);
            palette["ToggleButtonBorderThemeThickness"] = new Thickness(0);
            palette["SplitButtonBorderThemeThickness"] = new Thickness(0);
            foreach (var state in new[] { "", "PointerOver", "Pressed", "Disabled" })
            {
                var disabled = state == "Disabled";
                var fill = palette["ButtonBackground" + state];
                var ink = palette[disabled ? "ButtonForegroundDisabled" : "ButtonForeground"];
                var accent = disabled ? fill : palette["AccentButtonBackground" + state];
                var onAccent = disabled ? ink : palette["AccentButtonForeground"];
                if (state is "PointerOver" or "Pressed") { palette["ButtonForeground" + state] = ink; }
                if (disabled) { palette["AccentButtonBackgroundDisabled"] = fill; }
                if (state != "") { palette["AccentButtonForeground" + state] = onAccent; }
                palette["ButtonBorderBrush" + state] = clear;
                palette["AccentButtonBorderBrush" + state] = clear;
                palette["ToggleButtonBackground" + state] = fill;
                palette["ToggleButtonForeground" + state] = ink;
                palette["ToggleButtonBorderBrush" + state] = clear;
                palette["ToggleButtonBackgroundChecked" + state] = accent;
                palette["ToggleButtonForegroundChecked" + state] = onAccent;
                palette["ToggleButtonBorderBrushChecked" + state] = clear;
                palette["SplitButtonBackground" + state] = fill;
                palette["SplitButtonForeground" + state] = ink;
                palette["SplitButtonBorderBrush" + state] = clear;
            }
        }
    }

    private static void LogCrash(Exception exception)
    {
        try
        {
            var folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"MicChain","logs");
            Directory.CreateDirectory(folder);
            File.AppendAllText(Path.Combine(folder,"ui-crash.log"),$"{DateTimeOffset.UtcNow:o} {exception}\n");
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        try
        {
            ConfigureButtonResources();
            _window = new MainWindow();
            _window.Activate();
        }
        catch (Exception ex)
        {
            LogCrash(ex);
            throw;
        }
        AppInstance.GetCurrent().Activated += (_, _) => _window.DispatcherQueue.TryEnqueue(() =>
        {
            if (_window is MainWindow mixer) { mixer.RestoreFromTray(); }
            if (_window.AppWindow.Presenter is OverlappedPresenter presenter) { presenter.Restore(); }
            _window.Activate();
        });
    }
}
