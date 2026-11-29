using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;

namespace MicChain.EngineClient;

public sealed record EngineLaunchOptions
{
    /// <summary>Pipe name without the <c>\\.\pipe\</c> prefix.</summary>
    public string PipeName { get; init; } = EngineProtocol.DefaultPipeName;

    /// <summary>
    /// Engine executable to start when none is running. Defaults to the
    /// <c>MICCHAIN_ENGINE_PATH</c> environment variable, then to
    /// <c>yap-engine.exe</c> next to the app.
    /// </summary>
    public string? EnginePath { get; init; }

    /// <summary>How long a freshly started engine gets to begin serving.</summary>
    public TimeSpan StartupTimeout { get; init; } = TimeSpan.FromSeconds(10);
    public bool Ephemeral { get; init; }
    public bool ExitWhenIdle { get; init; }
    public string? SettingsPath { get; init; }
}

/// <summary>Finds a running engine or starts one, then connects to it.</summary>
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public static partial class EngineLauncher
{
    public const string EnginePathVariable = "MICCHAIN_ENGINE_PATH";
    public const string EngineFileName = "yap-engine.exe";

    // Long enough to reach an engine that is already serving. Used only when
    // its pipe exists, so it does not delay starting one when there is none.
    private static readonly TimeSpan ExistingEngineTimeout = TimeSpan.FromMilliseconds(250);

    /// <exception cref="EngineStartException">No engine could be found, started, or reached.</exception>
    public static async Task<EngineConnection> ConnectOrStartAsync(
        EngineLaunchOptions? options = null,
        CancellationToken cancellationToken = default)
    {
        options ??= new EngineLaunchOptions();

        if (PipeExists(options.PipeName))
        {
            try
            {
                return await EngineConnection
                    .ConnectAsync(options.PipeName, ExistingEngineTimeout, cancellationToken)
                    .ConfigureAwait(false);
            }
            catch (TimeoutException)
            {
                // The pipe went away or never answered; start an engine below.
            }
        }

        var enginePath = ResolveEnginePath(options);
        using var process = StartEngine(enginePath, options);

        try
        {
            return await EngineConnection
                .ConnectAsync(options.PipeName, options.StartupTimeout, cancellationToken)
                .ConfigureAwait(false);
        }
        catch (TimeoutException error)
        {
            var state = process.HasExited
                ? $"it exited with code {process.ExitCode}"
                : "it is running but not answering";
            throw new EngineStartException(
                $"Started the audio engine ({enginePath}) but could not connect to it: {state}.", error);
        }
    }

    /// <summary>
    /// Whether an engine serves the pipe. Asks Windows without connecting, unlike
    /// <see cref="File.Exists"/>, which would take up one of the engine's connections.
    /// Any answer but "no such pipe" (such as "all instances are busy") counts as existing.
    /// </summary>
    internal static bool PipeExists(string pipeName) =>
        WaitNamedPipe($@"\\.\pipe\{pipeName}", 1) || Marshal.GetLastPInvokeError() != ErrorFileNotFound;

    private const int ErrorFileNotFound = 2;

    [LibraryImport("kernel32.dll", EntryPoint = "WaitNamedPipeW", SetLastError = true, StringMarshalling = StringMarshalling.Utf16)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool WaitNamedPipe(string name, uint timeoutMilliseconds);

    private static string ResolveEnginePath(EngineLaunchOptions options)
    {
        var path = options.EnginePath
            ?? Environment.GetEnvironmentVariable(EnginePathVariable)
            ?? Path.Combine(AppContext.BaseDirectory, EngineFileName);

        if (!File.Exists(path))
        {
            throw new EngineStartException(
                $"The audio engine was not found at '{path}'. Build it with 'cargo build -p micchain-engine', " +
                $"or point {EnginePathVariable} at {EngineFileName}.");
        }

        return path;
    }

    private static Process StartEngine(string enginePath, EngineLaunchOptions options)
    {
        var start = new ProcessStartInfo(enginePath)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        start.ArgumentList.Add("--pipe");
        start.ArgumentList.Add($@"\\.\pipe\{options.PipeName}");
        if (options.ExitWhenIdle) { start.ArgumentList.Add("--exit-when-idle"); }
        if (options.Ephemeral) { start.ArgumentList.Add("--ephemeral"); }
        if (options.SettingsPath is { } path)
        {
            start.ArgumentList.Add("--settings");
            start.ArgumentList.Add(path);
        }

        try
        {
            return Process.Start(start)
                ?? throw new EngineStartException($"The audio engine at '{enginePath}' did not start.");
        }
        catch (Win32Exception error)
        {
            throw new EngineStartException($"The audio engine at '{enginePath}' could not be started: {error.Message}", error);
        }
    }
}
