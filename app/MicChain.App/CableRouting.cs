using MicChain.EngineClient;

namespace MicChain.App;

internal interface ICableEndpoints
{
    IReadOnlyList<CableEndpoint> Snapshot();
    IReadOnlyDictionary<(int Flow, int Role), string> Defaults();
    string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable);
    string? Enable(CableEndpoint endpoint);
    string? MatchFormats(Cable cable);
    string? ResetLevel(CableEndpoint endpoint);
}

/// <summary>The engine as cable routing sees it.</summary>
internal interface ICableEngine
{
    /// <summary>Where yap sends sound now, with Windows default resolved; null when unknown.</summary>
    string? Output { get; }

    /// <summary>
    /// Runs the steps as one engine command and shows the last reply; false when the
    /// engine was missing or busy, or the connection failed part way.
    /// </summary>
    Task<bool> RunAsync(Func<ICableEngineSession, Task> steps);
}

/// <summary>One engine command in progress.</summary>
internal interface ICableEngineSession
{
    /// <summary>The engine's settings when the command began.</summary>
    AudioSettings Settings { get; }
    Task<AudioState> ConfigureAsync(AudioConfiguration configuration);
    Task<AudioState> StartAsync();
}

/// <summary>The output yap sent to before it first fed a cable; it survives restarts.</summary>
internal interface ICableMemory
{
    string? OutputBeforeCable { get; set; }
}

internal enum CableOutcome
{
    /// <summary>Everything asked for happened.</summary>
    Done,
    /// <summary>The route changed, but something after it did not work; <see cref="CableChange.Problem"/> says what.</summary>
    Partial,
    /// <summary>The route did not change.</summary>
    Failed,
    /// <summary>yap already sends to that cable; nothing was done.</summary>
    AlreadyInUse,
}

/// <summary>What a cable change did and, unless it fully worked, the sentence to show.</summary>
internal sealed record CableChange(CableOutcome Outcome, string? Problem = null)
{
    public static readonly CableChange Done = new(CableOutcome.Done);
    public static CableChange Failed(string problem) => new(CableOutcome.Failed, problem);
    public static CableChange Partial(string problem) => new(CableOutcome.Partial, problem);
    /// <summary>For a repair, which changes no route: done or failed.</summary>
    public static CableChange From(string? problem) => problem is null ? Done : Failed(problem);
}

/// <summary>
/// Sends yap's output to a virtual cable, switches between cables, and stops
/// back to the output used before, for both the mixer's switcher and the Audio
/// settings card. Windows endpoints and the engine sit behind seams, so the
/// transitions run the same against a simulated Windows and engine in tests.
/// </summary>
/// <param name="poll">How long to wait between looks while Windows turns a cable on; 300 ms when null.</param>
internal sealed class CableRouting(ICableEndpoints endpoints, ICableEngine engine, ICableMemory memory, CancellationToken lifetime,
    TimeSpan? poll = null)
{
    private const int EnableAttempts = 10;
    private readonly TimeSpan _poll = poll ?? TimeSpan.FromMilliseconds(300);
    private const string EngineProblem = "yap could not apply the change. Try again.";
    private const string SelectProblem = "yap could not select the cable. Try again.";
    private int _look;

    public bool Busy { get; private set; }
    public event Action? BusyChanged;

    /// <summary>The cables from the latest finished look at Windows.</summary>
    public IReadOnlyList<Cable> Cables { get; private set; } = [];

    /// <summary>Where the output goes when yap stops feeding a cable: back where it was, else Windows default (null).</summary>
    public string? OutputAfterCable => RestoreOutput(Cables, memory.OutputBeforeCable);

    public IReadOnlyList<Cable> Discover() => CableSetup.FindCables(endpoints.Snapshot());

    /// <summary>Looks at Windows again; null when a later look started meanwhile, so only the latest look counts.</summary>
    public async Task<IReadOnlyList<Cable>?> RefreshAsync()
    {
        var mine = ++_look;
        var cables = await Task.Run(Discover);
        if (mine != _look) { return null; }
        return Cables = cables;
    }

    /// <summary>
    /// Sends the processed output to a cable, unmuted and running: turns the cable
    /// on in Windows if needed, remembers the physical output it replaces (not
    /// another cable's, when switching), and keeps monitoring on a physical output.
    /// </summary>
    public Task<CableChange> UseAsync(Cable cable)
    {
        if (Same(engine.Output, cable.Playback.Id)) { return Task.FromResult(new CableChange(CableOutcome.AlreadyInUse)); }
        return RunAsync(async () =>
        {
            var prepared = await Task.Run(() => PrepareAsync(cable));
            return prepared.Problem is { } problem ? CableChange.Failed(problem) : await RouteAsync(prepared.Cable);
        });
    }

    /// <summary>Stops feeding the cable and sends to the output used before it.</summary>
    public Task<CableChange> StopAsync() => RunAsync(async () =>
    {
        var leaving = CableSetup.InUse(Cables, engine.Output);
        var target = OutputAfterCable;
        var change = CableChange.Failed(EngineProblem);
        await engine.RunAsync(async session =>
        {
            var settings = session.Settings;
            var state = await session.ConfigureAsync(Configuration(settings, target, settings.MonitorDeviceId, settings.Muted));
            change = CableSetup.InUse(Cables, state.Settings.RenderDeviceId) is not null ? CableChange.Failed(EngineProblem)
                : state.Status != AudioStatus.Stopped && state.Error is { } error
                    ? CableChange.Partial($"yap no longer sends to {leaving?.Name ?? "the cable"}, but sound cannot play on the previous output: {error}")
                    : CableChange.Done;
        });
        return change;
    });

    public Task<CableChange> RepairAsync(CableAction action, Cable? cable) => RunAsync(async () => action switch
    {
        CableAction.Unmute => await engine.RunAsync(async session => await session.ConfigureAsync(Configuration(
            session.Settings, session.Settings.RenderDeviceId, session.Settings.MonitorDeviceId, muted: false)))
            ? CableChange.Done : CableChange.Failed(EngineProblem),
        CableAction.Start => await engine.RunAsync(async session => await session.StartAsync())
            ? CableChange.Done : CableChange.Failed(EngineProblem),
        CableAction.MatchFormats when cable is not null => CableChange.From(await Task.Run(() => endpoints.MatchFormats(cable))),
        CableAction.ResetLevels when cable is not null => CableChange.From(await Task.Run(() => ResetLevels(cable))),
        _ => CableChange.Done,
    });

    private async Task<CableChange> RunAsync(Func<Task<CableChange>> change)
    {
        if (Busy) { return CableChange.Failed("yap is still applying the previous change. Try again in a moment."); }
        Busy = true;
        BusyChanged?.Invoke();
        try { return await change(); }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { return CableChange.Done; }
        finally { Busy = false; BusyChanged?.Invoke(); }
    }

    /// <summary>Points the engine at a prepared cable and starts audio if it was stopped.</summary>
    private async Task<CableChange> RouteAsync(Cable cable)
    {
        var change = CableChange.Failed(SelectProblem);
        var routed = false;
        var finished = await engine.RunAsync(async session =>
        {
            var settings = session.Settings;
            var cables = Cables;
            var state = await session.ConfigureAsync(CableConfiguration(settings, cable, cables, memory.OutputBeforeCable));
            if (!Same(state.Settings.RenderDeviceId, cable.Playback.Id)) { return; }
            routed = true;
            // Switching from one cable to another keeps the physical output from before the first.
            if (CableSetup.InUse(cables, settings.RenderDeviceId) is null)
            {
                memory.OutputBeforeCable = settings.RenderDeviceId ?? string.Empty;
            }
            if (!state.Settings.Enabled) { state = await session.StartAsync(); }
            change = state.Status == AudioStatus.Running ? CableChange.Done
                : CableChange.Partial(state.Error ?? "Cable selected. Check your input and start audio to send sound.");
        });
        // The engine took the cable, then the connection failed before audio started.
        if (!finished && routed) { change = CableChange.Partial("Cable selected, but yap could not start audio. Try again."); }
        return change;
    }

    private async Task<(Cable Cable, string? Problem)> PrepareAsync(Cable cable)
    {
        if (!cable.Enabled)
        {
            var before = endpoints.Defaults();
            string? problem = null, restoreProblem = null;
            try
            {
                problem = (cable.Playback.Enabled ? null : endpoints.Enable(cable.Playback))
                    ?? (cable.Recording.Enabled ? null : endpoints.Enable(cable.Recording));
                // Give Windows time to publish the pair and settle default devices.
                if (problem is not null) { await Task.Delay(_poll, lifetime); }
                for (var attempt = 0; problem is null && attempt < EnableAttempts && !cable.Enabled; attempt++)
                {
                    await Task.Delay(_poll, lifetime);
                    cable = Discover().FirstOrDefault(found => Same(found.Playback.Id, cable.Playback.Id)) ?? cable;
                }
                if (problem is null && !cable.Enabled)
                {
                    problem = $"{cable.Name} did not turn on. Enable both devices in Windows sound settings.";
                }
            }
            finally { restoreProblem = endpoints.RestoreDefaults(before, cable); }
            if (restoreProblem is not null) { return (cable, problem is null ? restoreProblem : $"{problem} {restoreProblem}"); }
            if (problem is not null) { return (cable, problem); }
        }

        if (cable.CopiesWithoutConverting && !cable.FormatsMatch && endpoints.MatchFormats(cable) is { } formatProblem)
        {
            return (cable, formatProblem);
        }
        return (cable, ResetLevels(cable));
    }

    private string? ResetLevels(Cable cable) =>
        (cable.Playback.LevelDb is null ? null : endpoints.ResetLevel(cable.Playback))
        ?? (cable.Recording.LevelDb is null ? null : endpoints.ResetLevel(cable.Recording));

    /// <summary>
    /// The defaults to put back after turning a cable on: only those Windows moved onto
    /// the cable's own side. A default moved anywhere else was the user's or another app's choice.
    /// </summary>
    internal static IReadOnlyList<(int Flow, int Role, string Id)> DefaultsToRestore(
        IReadOnlyDictionary<(int Flow, int Role), string> before, IReadOnlyDictionary<(int Flow, int Role), string> now, Cable cable) =>
        before.Where(entry => now.TryGetValue(entry.Key, out var current)
                && Same(current, entry.Key.Flow == 0 ? cable.Playback.Id : cable.Recording.Id)
                && !Same(current, entry.Value))
            .Select(entry => (entry.Key.Flow, entry.Key.Role, entry.Value))
            .ToList();

    /// <summary>The distinct problems in order, joined into one message; null when there were none.</summary>
    internal static string? JoinProblems(IEnumerable<string?> problems)
    {
        var distinct = problems.OfType<string>().Distinct().ToList();
        return distinct.Count == 0 ? null : string.Join(" ", distinct);
    }

    internal static string? RestoreOutput(IReadOnlyList<Cable> cables, string? previous) =>
        !string.IsNullOrEmpty(previous) && CableSetup.InUse(cables, previous) is null ? previous : null;

    internal static AudioConfiguration Configuration(AudioSettings settings, string? output, string? monitor, bool muted) =>
        new(settings.CaptureDeviceId, output, settings.CaptureChannel, settings.GainDb,
            muted, settings.LowLatency, settings.MonitorEnabled, monitor);

    internal static AudioConfiguration CableConfiguration(AudioSettings settings, Cable cable, IReadOnlyList<Cable> cables, string? previous)
    {
        var monitor = settings.MonitorDeviceId;
        if (monitor is null || Same(monitor, cable.Playback.Id) || CableSetup.InUse(cables, monitor) is not null)
        {
            // The remembered output stands in only while yap already feeds a cable; otherwise
            // the current output (null for Windows default) is what the user hears.
            monitor = CableSetup.InUse(cables, settings.RenderDeviceId) is not null
                ? RestoreOutput(cables, previous)
                : RestoreOutput(cables, settings.RenderDeviceId);
        }
        return Configuration(settings, cable.Playback.Id, monitor, muted: false);
    }

    internal static bool Same(string? left, string? right) => string.Equals(left, right, StringComparison.OrdinalIgnoreCase);
}
