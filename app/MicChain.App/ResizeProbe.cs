using System.Diagnostics;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;

namespace MicChain.App;

/// <summary>
/// Measures what a live window resize costs the UI thread. Test sessions only:
/// with YAP_UI_RESIZE_PROBE set to a file path, each time "path.go"
/// appears the app sweeps its own window through drag-like size changes (one per
/// frame), and writes per-phase timings to the path. Each step times the
/// resize itself (WM_SIZE and XamlRoot.Changed handlers) and the layout pass it
/// causes (measure, arrange and every SizeChanged handler), and the probe also
/// records the interval between rendered frames.
/// </summary>
internal static class ResizeProbe
{
    public static string? OutputPath => UiTestSession.Active
        && Environment.GetEnvironmentVariable("YAP_UI_RESIZE_PROBE") is { Length: > 0 } path ? path : null;

    /// <summary>Time spent in named sections during the current phase; only collected while the probe runs.</summary>
    private static Dictionary<string, (long Ticks, int Count, long Bytes)>? _sections;

    /// <summary>Starts timing a section; dispose the result to stop. Free when the probe is not running.</summary>
    public static SectionTimer Time(string name) => new(_sections is null ? null : name);

    public readonly struct SectionTimer(string? name) : IDisposable
    {
        private readonly long _start = name is null ? 0 : Stopwatch.GetTimestamp();
        private readonly long _bytes = name is null ? 0 : GC.GetAllocatedBytesForCurrentThread();
        public void Dispose()
        {
            if (name is null || _sections is not { } sections) { return; }
            var (ticks, count, bytes) = sections.GetValueOrDefault(name);
            sections[name] = (ticks + Stopwatch.GetTimestamp() - _start, count + 1, bytes + GC.GetAllocatedBytesForCurrentThread() - _bytes);
        }
    }

    public static void Arm(Window window, FrameworkElement root)
    {
        if (OutputPath is not { } path) { return; }
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(100) };
        timer.Tick += async (_, _) =>
        {
            if (!File.Exists(path + ".go")) { return; }
            timer.Stop();
            File.Delete(path + ".go");
            try { await RunAsync(window, root, path); }
            catch (Exception e) { File.WriteAllText(path, JsonSerializer.Serialize(new { error = e.ToString() })); }
            // Ready for another run.
            timer.Start();
        };
        timer.Start();
    }

    private sealed record Phase(string Name, IReadOnlyList<SizeInt32> Sizes);

    private static IEnumerable<int> Sweep(int from, int to, int step)
    {
        var direction = Math.Sign(to - from);
        for (var v = from; direction > 0 ? v <= to : v >= to; v += direction * step) { yield return v; }
    }

    private static Phase Widths(string name, int from, int to, int height, int step) =>
        new(name, Sweep(from, to, step).Concat(Sweep(to, from, step)).Select(w => new SizeInt32(w, height)).ToList());

    private static async Task RunAsync(Window window, FrameworkElement root, string path)
    {
        var appWindow = window.AppWindow;
        var original = appWindow.Size;
        var dpi = root.XamlRoot?.RasterizationScale ?? 1;
        int Px(double dip) => (int)Math.Round(dip * dpi);
        // Logical sizes: wide split view, narrow tabbed view, a drag across the
        // tab/wrap breakpoints (780 and 700), and a height drag.
        var phases = new[]
        {
            Widths("split-width", Px(1400), Px(1000), Px(900), Px(4)),
            Widths("tabs-width", Px(760), Px(420), Px(900), Px(4)),
            Widths("cross-breakpoints", Px(1100), Px(600), Px(900), Px(6)),
            new Phase("split-height", Sweep(Px(900), Px(560), Px(4)).Concat(Sweep(Px(560), Px(900), Px(4))).Select(h => new SizeInt32(Px(1200), h)).ToList()),
        };
        var frame = new FrameWaiter();
        var results = new List<object>();
        try
        {
            foreach (var phase in phases)
            {
                appWindow.Resize(phase.Sizes[0]);
                root.UpdateLayout();
                for (var i = 0; i < 10; i++) { await frame.Next(); }
                var resize = new List<double>(); var layout = new List<double>(); var frames = new List<double>();
                var last = 0L;
                _sections = [];
                var allocated = GC.GetAllocatedBytesForCurrentThread();
                var gen0 = GC.CollectionCount(0);
                foreach (var size in phase.Sizes)
                {
                    var now = await frame.Next();
                    if (last != 0) { frames.Add(Ms(now - last)); }
                    last = now;
                    var t0 = Stopwatch.GetTimestamp();
                    appWindow.Resize(size);
                    var t1 = Stopwatch.GetTimestamp();
                    root.UpdateLayout();
                    var t2 = Stopwatch.GetTimestamp();
                    resize.Add(Ms(t1 - t0)); layout.Add(Ms(t2 - t1));
                }
                allocated = GC.GetAllocatedBytesForCurrentThread() - allocated;
                gen0 = GC.CollectionCount(0) - gen0;
                var sections = _sections.ToDictionary(p => p.Key, p => new { msPerStep = Math.Round(Ms(p.Value.Ticks) / phase.Sizes.Count, 3), calls = p.Value.Count, kbPerCall = Math.Round(p.Value.Bytes / 1024.0 / Math.Max(1, p.Value.Count), 2) });
                _sections = null;
                var total = resize.Zip(layout, (a, b) => a + b).ToList();
                results.Add(new
                {
                    phase = phase.Name, steps = phase.Sizes.Count,
                    resizeMs = Stats(resize), layoutMs = Stats(layout), stepMs = Stats(total), frameIntervalMs = Stats(frames),
                    framesOver20ms = frames.Count(f => f > 20),
                    managedKBPerStep = Math.Round(allocated / 1024.0 / phase.Sizes.Count, 1), gen0Collections = gen0, sections,
                });
            }
        }
        finally
        {
            frame.Dispose();
            appWindow.Resize(original);
        }
        var report = new { dpi, phases = results };
        File.WriteAllText(path, JsonSerializer.Serialize(report, new JsonSerializerOptions { WriteIndented = true }));
    }

    private static double Ms(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;

    private static object Stats(List<double> values)
    {
        if (values.Count == 0) { return new { }; }
        var sorted = values.Order().ToArray();
        double At(double q) => sorted[Math.Min(sorted.Length - 1, (int)Math.Floor(q * (sorted.Length - 1)))];
        return new { mean = Math.Round(values.Average(), 3), p50 = Math.Round(At(0.5), 3), p95 = Math.Round(At(0.95), 3), max = Math.Round(sorted[^1], 3) };
    }

    /// <summary>Completes once per rendered frame with that frame's timestamp.</summary>
    private sealed class FrameWaiter : IDisposable
    {
        private TaskCompletionSource<long>? _next;
        public FrameWaiter() { CompositionTarget.Rendering += OnRendering; }
        public Task<long> Next() { _next = new(TaskCreationOptions.None); return _next.Task; }
        private void OnRendering(object? sender, object e) { var next = _next; _next = null; next?.TrySetResult(Stopwatch.GetTimestamp()); }
        public void Dispose() => CompositionTarget.Rendering -= OnRendering;
    }
}
