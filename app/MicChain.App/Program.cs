using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.Windows.AppLifecycle;
using MicChain.EngineClient;
using System.Runtime.InteropServices;

namespace MicChain.App;

internal static class Program
{
    private static Task<EngineConnection>? _engineStart;

    /// <summary>
    /// The connection begun while the window loads; null once taken. The engine
    /// starts in its own process, so there is no reason to wait for the window first.
    /// </summary>
    internal static Task<EngineConnection>? TakeEngineStart() => Interlocked.Exchange(ref _engineStart, null);

    /// <summary>Runs once the app has exited, such as a downloaded update's installer.</summary>
    internal static Action? AfterExit { get; set; }

    [STAThread]
    private static void Main()
    {
        WinRT.ComWrappersSupport.InitializeComWrappers();
        var instance = AppInstance.FindOrRegisterForKey(UiTestSession.InstanceKey);
        if (!instance.IsCurrent)
        {
            var activation = AppInstance.GetCurrent().GetActivatedEventArgs();
            using var redirected = new EventWaitHandle(false, EventResetMode.ManualReset);
            var task = Task.Run(async () =>
            {
                try { await instance.RedirectActivationToAsync(activation); }
                finally { redirected.Set(); }
            });
            // Pump COM on the STA while redirection runs, as the App SDK requires.
            Marshal.ThrowExceptionForHR(CoWaitForMultipleHandles(0, uint.MaxValue, 1,
                [redirected.SafeWaitHandle.DangerousGetHandle()], out _));
            task.GetAwaiter().GetResult();
            return;
        }
        _engineStart = Task.Run(() => EngineLauncher.ConnectOrStartAsync(UiTestSession.EngineOptions));
        Application.Start(args =>
        {
            var queue = DispatcherQueue.GetForCurrentThread();
            SynchronizationContext.SetSynchronizationContext(new DispatcherQueueSynchronizationContext(queue));
            _ = new App();
        });
        AfterExit?.Invoke();
    }

    [DllImport("ole32.dll", ExactSpelling = true)]
    private static extern int CoWaitForMultipleHandles(uint flags, uint milliseconds,
        uint count, IntPtr[] handles, out uint index);
}
