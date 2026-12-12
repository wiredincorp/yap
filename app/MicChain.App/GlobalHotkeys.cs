using System.Runtime.InteropServices;

namespace MicChain.App;

/// <summary>
/// Registers system-wide hotkeys with RegisterHotKey on a thread of its own,
/// so they work while a game or a full-screen app has the keyboard. WM_HOTKEY
/// only reports the press; for a key that has to report its release too
/// (push-to-talk) the thread polls that key every 15 ms while it is held.
/// Nothing here hooks the keyboard. Events are raised on the hotkey thread.
/// </summary>
public sealed class GlobalHotkeys : IDisposable
{
    private const uint WM_QUIT = 0x0012, WM_TIMER = 0x0113, WM_HOTKEY = 0x0312, WM_APP_APPLY = 0x8001;
    private const uint MOD_NOREPEAT = 0x4000;
    private const uint PollMs = 15;

    private readonly Thread _thread;
    private readonly TaskCompletionSource<uint> _started = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly object _gate = new();
    private (IReadOnlyList<Registration> Keys, TaskCompletionSource<IReadOnlyDictionary<string, int>> Done)? _pending;
    private bool _disposed;

    /// <summary>One hotkey to register. <paramref name="WatchRelease"/> also reports when its key is let go.</summary>
    public sealed record Registration(string Action, Hotkey Key, bool WatchRelease);

    /// <summary>A registered hotkey was pressed; the argument is its action.</summary>
    public event Action<string>? Pressed;

    /// <summary>A hotkey registered with WatchRelease was let go.</summary>
    public event Action<string>? Released;

    public GlobalHotkeys()
    {
        _thread = new Thread(Run) { IsBackground = true, Name = "yap hotkeys" };
        _thread.SetApartmentState(ApartmentState.STA);
        _thread.Start();
    }

    /// <summary>
    /// Replaces every registered hotkey with <paramref name="keys"/>. The result
    /// maps each action to 0 when it registered, or to Windows' error code
    /// (<see cref="HotkeyPlan.AlreadyRegistered"/> when another app has it).
    /// </summary>
    public async Task<IReadOnlyDictionary<string, int>> ApplyAsync(IReadOnlyList<Registration> keys)
    {
        var threadId = await _started.Task.ConfigureAwait(false);
        var done = new TaskCompletionSource<IReadOnlyDictionary<string, int>>(TaskCreationOptions.RunContinuationsAsynchronously);
        lock (_gate)
        {
            if (_disposed) { return new Dictionary<string, int>(); }
            // A newer request replaces one the thread has not picked up yet.
            _pending?.Done.TrySetResult(new Dictionary<string, int>());
            _pending = (keys, done);
        }
        if (!PostThreadMessage(threadId, WM_APP_APPLY, 0, 0)) { lock (_gate) { if (_pending?.Done == done) { _pending = null; } } return new Dictionary<string, int>(); }
        return await done.Task.ConfigureAwait(false);
    }

    private void Run()
    {
        // Any call that reads messages creates this thread's queue before others post to it.
        PeekMessage(out _, 0, 0, 0, 0);
        _started.TrySetResult(GetCurrentThreadId());

        var registered = new Dictionary<int, Registration>();
        (int Id, int Key, string Action)? held = null;
        nuint timer = 0;

        void StopPolling()
        {
            if (timer != 0) { KillTimer(0, timer); timer = 0; }
            held = null;
        }

        void ReleaseHeld()
        {
            if (held is { } h) { StopPolling(); Released?.Invoke(h.Action); }
        }

        while (GetMessage(out var message, 0, 0, 0) > 0)
        {
            switch (message.Message)
            {
                case WM_APP_APPLY:
                    ReleaseHeld();
                    foreach (var id in registered.Keys) { UnregisterHotKey(0, id); }
                    registered.Clear();
                    (IReadOnlyList<Registration> Keys, TaskCompletionSource<IReadOnlyDictionary<string, int>> Done)? request;
                    lock (_gate) { request = _pending; _pending = null; }
                    if (request is not { } r) { break; }
                    var results = new Dictionary<string, int>();
                    var next = 1;
                    foreach (var key in r.Keys)
                    {
                        var id = next++;
                        if (RegisterHotKey(0, id, (uint)key.Key.Modifiers | MOD_NOREPEAT, (uint)key.Key.Key))
                        {
                            registered[id] = key;
                            results[key.Action] = 0;
                        }
                        else { results[key.Action] = Marshal.GetLastPInvokeError(); }
                    }
                    r.Done.TrySetResult(results);
                    break;
                case WM_HOTKEY when registered.TryGetValue((int)message.WParam, out var hit):
                    if (hit.WatchRelease)
                    {
                        if (held?.Id == (int)message.WParam) { break; }
                        ReleaseHeld();
                        held = ((int)message.WParam, hit.Key.Key, hit.Action);
                        timer = SetTimer(0, 0, PollMs, 0);
                        // Never unmute if Windows could not start watching for release.
                        if (timer == 0) { held = null; break; }
                    }
                    Pressed?.Invoke(hit.Action);
                    break;
                case WM_TIMER when message.Hwnd == 0 && held is { } h && (nuint)message.WParam == timer:
                    // The high bit is set while the key is down, in whichever app has focus.
                    if ((GetAsyncKeyState(h.Key) & 0x8000) == 0) { ReleaseHeld(); }
                    break;
                default:
                    if (message.Hwnd != 0) { DispatchMessage(ref message); }
                    break;
            }
        }
        StopPolling();
        foreach (var id in registered.Keys) { UnregisterHotKey(0, id); }
        lock (_gate) { _pending?.Done.TrySetResult(new Dictionary<string, int>()); _pending = null; }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) { return; }
            _disposed = true;
        }
        if (_started.Task.IsCompleted) { PostThreadMessage(_started.Task.Result, WM_QUIT, 0, 0); }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Msg
    {
        public nint Hwnd;
        public uint Message;
        public nuint WParam;
        public nint LParam;
        public uint Time;
        public int X, Y;
        public uint Private;
    }

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool RegisterHotKey(nint hwnd, int id, uint modifiers, uint key);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnregisterHotKey(nint hwnd, int id);

    [DllImport("user32.dll", EntryPoint = "GetMessageW")]
    private static extern int GetMessage(out Msg message, nint hwnd, uint min, uint max);

    [DllImport("user32.dll", EntryPoint = "PeekMessageW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PeekMessage(out Msg message, nint hwnd, uint min, uint max, uint remove);

    [DllImport("user32.dll", EntryPoint = "DispatchMessageW")]
    private static extern nint DispatchMessage(ref Msg message);

    [DllImport("user32.dll", EntryPoint = "PostThreadMessageW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostThreadMessage(uint threadId, uint message, nuint wParam, nint lParam);

    [DllImport("user32.dll")]
    private static extern nuint SetTimer(nint hwnd, nuint id, uint elapse, nint callback);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool KillTimer(nint hwnd, nuint id);

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int key);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();
}
