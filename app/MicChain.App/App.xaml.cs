using Microsoft.UI.Xaml;
using Microsoft.Windows.AppLifecycle;
using Microsoft.UI.Windowing;

namespace MicChain.App;

public partial class App : Application
{
    private Window? _window;

    public App()
    {
        InitializeComponent();
        UnhandledException += (_, e) => LogCrash(e.Exception);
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
        _window = new MainWindow();
        _window.Activate();
        AppInstance.GetCurrent().Activated += (_, _) => _window.DispatcherQueue.TryEnqueue(() =>
        {
            if (_window is MainWindow mixer) { mixer.RestoreFromTray(); }
            if (_window.AppWindow.Presenter is OverlappedPresenter presenter) { presenter.Restore(); }
            _window.Activate();
        });
    }
}
