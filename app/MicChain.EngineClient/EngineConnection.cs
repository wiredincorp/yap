using System.Buffers;
using System.Collections.Concurrent;
using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;

namespace MicChain.EngineClient;

/// <summary>
/// A live control connection to the engine. Requests may be issued from any thread;
/// events are raised on a thread-pool thread.
/// </summary>
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class EngineConnection : IAsyncDisposable
{
    private readonly NamedPipeClientStream _pipe;
    private readonly ConcurrentDictionary<long, TaskCompletionSource<JsonElement>> _pending = new();
    private readonly SemaphoreSlim _writeLock = new(1, 1);
    private readonly CancellationTokenSource _closing = new();
    private Task _readLoop = Task.CompletedTask;
    private Task _meterLoop = Task.CompletedTask;
    private MeterReader? _meters;
    private AnalysisReader? _analysis;
    private AnalysisReader? _headphoneAnalysis;
    private long _nextId;
    private int _disposed;

    private EngineConnection(NamedPipeClientStream pipe) => _pipe = pipe;

    /// <summary>Identity reported by the engine during the handshake.</summary>
    public EngineInfo Info { get; private set; } = null!;

    /// <summary>Raised with the full, current device list whenever it changes.</summary>
    public event EventHandler<DeviceList>? DevicesChanged;
    public event EventHandler<AudioState>? AudioStateChanged;
    public event EventHandler<AudioMeters>? AudioMetersChanged;
    /// <summary>A plugin's own editor changed parameter values.</summary>
    public event EventHandler<PluginParametersChanged>? PluginParametersChanged;
    /// <summary>A native plugin editor window opened or closed.</summary>
    public event EventHandler<PluginEditorChanged>? PluginEditorChanged;
    /// <summary>An embedded plugin editor changed its own size.</summary>
    public event EventHandler<PluginEditorResized>? PluginEditorResized;

    /// <summary>Raised once when the engine goes away. Not raised for a local dispose.</summary>
    public event EventHandler? Disconnected;

    /// <summary>
    /// Connects to a running engine and performs the handshake.
    /// </summary>
    /// <exception cref="TimeoutException">No engine was serving the pipe within <paramref name="timeout"/>.</exception>
    /// <exception cref="EngineStartException">The engine speaks a different protocol version.</exception>
    public static async Task<EngineConnection> ConnectAsync(
        string pipeName,
        TimeSpan timeout,
        CancellationToken cancellationToken = default)
    {
        var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        var connection = new EngineConnection(pipe);
        try
        {
            await pipe.ConnectAsync(timeout, cancellationToken).ConfigureAwait(false);
            connection._readLoop = Task.Run(connection.ReadLoopAsync, CancellationToken.None);

            using var handshake = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            handshake.CancelAfter(timeout);
            connection.Info = await connection
                .RequestAsync(EngineProtocol.EngineHello, EngineJsonContext.Default.EngineInfo, handshake.Token)
                .ConfigureAwait(false);

            if (connection.Info.Protocol != EngineProtocol.Version)
            {
                throw new EngineStartException(
                    $"The engine speaks protocol {connection.Info.Protocol}, but this app needs protocol " +
                    $"{EngineProtocol.Version}. Engine version: {connection.Info.Version}.");
            }

            if (connection.Info.Capabilities is not { } capabilities
                || !capabilities.Contains("chain.v1") || !capabilities.Contains("meters.shared.v1") || !capabilities.Contains("monitor.v1"))
            {
                throw new EngineStartException("This app needs the current yap engine. Choose 'Stop audio and exit' in the old yap/MicChain tray menu, then reconnect.");
            }
            var descriptor = await connection.RequestAsync("meters.open", EngineJsonContext.Default.MeterDescriptor, handshake.Token).ConfigureAwait(false);
            connection._meters = new MeterReader(descriptor);
            connection._meterLoop = Task.Run(connection.PollMetersAsync, CancellationToken.None);
            if (capabilities.Contains("analysis.v1"))
            {
                var analysis = await connection.RequestAsync("analysis.open", EngineJsonContext.Default.MeterDescriptor, handshake.Token).ConfigureAwait(false);
                connection._analysis = new AnalysisReader(analysis);
            }
            if (capabilities.Contains("headphones.v1"))
            {
                var headphones = await connection.RequestAsync("headphones.analysis", EngineJsonContext.Default.MeterDescriptor, handshake.Token).ConfigureAwait(false);
                connection._headphoneAnalysis = new AnalysisReader(headphones);
            }
            return connection;
        }
        catch
        {
            await connection.DisposeAsync().ConfigureAwait(false);
            throw;
        }
    }

    public Task<DeviceList> ListDevicesAsync(CancellationToken cancellationToken = default) =>
        RequestAsync(EngineProtocol.DevicesList, EngineJsonContext.Default.DeviceList, cancellationToken);

    public Task<AudioState> GetAudioStateAsync(CancellationToken cancellationToken = default) =>
        RequestAsync("audio.getState", EngineJsonContext.Default.AudioState, cancellationToken);

    public Task<AudioState> StartAudioAsync(CancellationToken cancellationToken = default) =>
        RequestAsync("audio.start", EngineJsonContext.Default.AudioState, cancellationToken);

    public Task<AudioState> StopAudioAsync(CancellationToken cancellationToken = default) =>
        RequestAsync("audio.stop", EngineJsonContext.Default.AudioState, cancellationToken);

    public Task<AudioState> ConfigureAudioAsync(AudioConfiguration configuration, CancellationToken cancellationToken = default) =>
        RequestAsync("audio.configure", EngineJsonContext.Default.AudioState, cancellationToken,
            JsonSerializer.SerializeToElement(configuration, EngineJsonContext.Default.AudioConfiguration));

    public Task<JsonElement> ShutdownAsync(CancellationToken cancellationToken = default) =>
        RequestAsync("engine.shutdown", EngineJsonContext.Default.JsonElement, cancellationToken);

    public Task<AudioState> SetChainAsync(ChainConfig chain, CancellationToken token = default) =>
        RequestAsync("chain.set", EngineJsonContext.Default.AudioState, token,
            JsonSerializer.SerializeToElement(chain, EngineJsonContext.Default.ChainConfig));

    public Task<AudioState> ConfigureHeadphonesAsync(HeadphoneConfiguration configuration, CancellationToken token = default) =>
        RequestAsync("headphones.configure", EngineJsonContext.Default.AudioState, token,
            JsonSerializer.SerializeToElement(configuration, EngineJsonContext.Default.HeadphoneConfiguration));

    public Task<AudioState> SetHeadphoneChainAsync(ChainConfig chain, CancellationToken token = default) =>
        RequestAsync("headphones.setChain", EngineJsonContext.Default.AudioState, token,
            JsonSerializer.SerializeToElement(chain, EngineJsonContext.Default.ChainConfig));

    public Task<PresetList> ListPresetsAsync(CancellationToken token = default) =>
        RequestAsync("presets.list", EngineJsonContext.Default.PresetList, token);

    public Task<PresetList> SavePresetAsync(string name, CancellationToken token = default) =>
        RequestAsync("presets.save", EngineJsonContext.Default.PresetList, token,
            JsonSerializer.SerializeToElement(new PresetName(name), EngineJsonContext.Default.PresetName));

    public Task<AudioState> LoadPresetAsync(string name, CancellationToken token = default) =>
        RequestAsync("presets.load", EngineJsonContext.Default.AudioState, token,
            JsonSerializer.SerializeToElement(new PresetName(name), EngineJsonContext.Default.PresetName));

    public Task<PresetDocument> ExportPresetAsync(string name, CancellationToken token = default) =>
        RequestAsync("presets.export", EngineJsonContext.Default.PresetDocument, token,
            JsonSerializer.SerializeToElement(new PresetName(name), EngineJsonContext.Default.PresetName));

    public Task<PresetList> ImportPresetAsync(string json, CancellationToken token = default) =>
        RequestAsync("presets.import", EngineJsonContext.Default.PresetList, token,
            JsonSerializer.SerializeToElement(new PresetDocument(json), EngineJsonContext.Default.PresetDocument));

    /// <summary>Removes a saved preset and its file. Needs "presets.manage.v1".</summary>
    public Task<PresetList> DeletePresetAsync(string name, CancellationToken token = default) =>
        RequestAsync("presets.delete", EngineJsonContext.Default.PresetList, token,
            JsonSerializer.SerializeToElement(new PresetName(name), EngineJsonContext.Default.PresetName));

    public Task<AudioState> ResumePluginsAsync(CancellationToken token = default) =>
        RequestAsync("plugins.resume", EngineJsonContext.Default.AudioState, token);

    /// <summary>
    /// Retries one quarantined plugin instance (it crashed and was turned off) with a fresh
    /// instance, leaving the rest of the chain running. Needs "plugins.quarantine.v1".
    /// </summary>
    public Task<AudioState> RetryPluginAsync(string id, CancellationToken token = default) =>
        RequestAsync("plugins.resume", EngineJsonContext.Default.AudioState, token,
            JsonSerializer.SerializeToElement(new PluginInstance(id), EngineJsonContext.Default.PluginInstance));

    /// <summary>What each plugin did the first time it loaded. Needs "plugins.compat.v1".</summary>
    public async Task<IReadOnlyList<PluginCompatibility>> GetPluginCompatibilityAsync(CancellationToken token = default) =>
        (await RequestAsync("plugins.compatibility", EngineJsonContext.Default.PluginCompatibilityList, token).ConfigureAwait(false)).Plugins;

    /// <summary>
    /// Devices, formats, the buffer plan, counters and plugins as plain text. It holds no audio,
    /// and the engine sends it nowhere but here. Needs "diagnostics.v1".
    /// </summary>
    public async Task<string> GetDiagnosticsAsync(CancellationToken token = default) =>
        (await RequestAsync("diagnostics.report", EngineJsonContext.Default.DiagnosticsReport, token).ConfigureAwait(false)).Text;

    /// <summary>
    /// Listens to the recording side of the cable yap plays into for a few seconds more, as
    /// Discord would, and says whether yap's sound arrives there. Needs "cable.check.v1".
    /// </summary>
    public Task<CableHearing> CheckCableAsync(CancellationToken token = default) =>
        RequestAsync("cable.check", EngineJsonContext.Default.CableHearing, token);

    /// <summary>
    /// Where the running path's delay comes from: input buffer, pacing margin, each effect,
    /// output buffer and the output device or cable. Needs "audio.delay.v1" and running audio;
    /// the engine answers with an error while audio is stopped.
    /// </summary>
    public Task<DelayBreakdown> GetDelayAsync(CancellationToken token = default) =>
        RequestAsync("audio.delay", EngineJsonContext.Default.DelayBreakdown, token);

    /// <summary>
    /// "Talk for 5 seconds": with <paramref name="start"/>, the engine starts measuring the
    /// microphone's level (audio must run); every call says how far it is, or what it found.
    /// It only measures and changes nothing. Needs "level.check.v1".
    /// </summary>
    public Task<LevelReading> CheckLevelAsync(bool start, CancellationToken token = default) =>
        RequestAsync("level.check", EngineJsonContext.Default.LevelReading, token,
            JsonSerializer.SerializeToElement(new LevelCheckRequest(start), EngineJsonContext.Default.LevelCheckRequest));

    /// <summary>
    /// Records <paramref name="seconds"/> of the processed microphone, then plays them on the
    /// monitor (or the Windows default output) so you hear yourself as others do. Replaces a
    /// check under way. Needs "soundCheck.v1" and running audio.
    /// </summary>
    public Task<SoundCheckState> StartSoundCheckAsync(double seconds = 10, CancellationToken token = default) =>
        RequestAsync("soundCheck.start", EngineJsonContext.Default.SoundCheckState, token,
            JsonSerializer.SerializeToElement(new SoundCheckStart(seconds), EngineJsonContext.Default.SoundCheckStart));

    /// <summary>Stops the sound check, recording or playing.</summary>
    public Task<SoundCheckState> StopSoundCheckAsync(CancellationToken token = default) =>
        RequestAsync("soundCheck.stop", EngineJsonContext.Default.SoundCheckState, token);

    /// <summary>Where the sound check is.</summary>
    public Task<SoundCheckState> GetSoundCheckAsync(CancellationToken token = default) =>
        RequestAsync("soundCheck.state", EngineJsonContext.Default.SoundCheckState, token);

    /// <summary>
    /// Plays a soundboard sound (a WAV file) into the microphone, between two points in
    /// milliseconds; playing it again restarts it. Needs "soundboard.v1" and running audio.
    /// </summary>
    public Task<SoundboardState> PlaySoundAsync(string id, string path, double startMs, double? endMs, double gain, CancellationToken token = default) =>
        RequestAsync("sounds.play", EngineJsonContext.Default.SoundboardState, token,
            JsonSerializer.SerializeToElement(new SoundPlayRequest(id, path, startMs, endMs, gain), EngineJsonContext.Default.SoundPlayRequest));

    /// <summary>Stops sound <paramref name="id"/>, or every sound, with a short fade.</summary>
    public Task<SoundboardState> StopSoundsAsync(string? id = null, CancellationToken token = default) =>
        RequestAsync("sounds.stop", EngineJsonContext.Default.SoundboardState, token,
            JsonSerializer.SerializeToElement(new SoundStopRequest(id), EngineJsonContext.Default.SoundStopRequest));

    public Task<SoundboardState> GetSoundsAsync(CancellationToken token = default) =>
        RequestAsync("sounds.state", EngineJsonContext.Default.SoundboardState, token);

    /// <summary>The soundboard's volume, linear (1 is as recorded).</summary>
    public Task<SoundboardState> SetSoundVolumeAsync(double volume, CancellationToken token = default) =>
        RequestAsync("sounds.volume", EngineJsonContext.Default.SoundboardState, token,
            JsonSerializer.SerializeToElement(new SoundVolumeRequest(volume), EngineJsonContext.Default.SoundVolumeRequest));

    /// <summary>Apps with sound now, and apps routed before. Needs "apps.audio.v1".</summary>
    public async Task<IReadOnlyList<AppAudioInfo>> GetAppsAsync(CancellationToken token = default) =>
        (await RequestAsync("apps.list", EngineJsonContext.Default.AppAudioList, token).ConfigureAwait(false)).Apps;

    /// <summary>
    /// Sends app <paramref name="exe"/>'s sound into the microphone, or stops, or sets its volume,
    /// or moves it to app group <paramref name="group"/> ("" for the default one; needs "channels.v1").
    /// </summary>
    public async Task<IReadOnlyList<AppAudioInfo>> SetAppAsync(string exe, string? name, bool? enabled, double? gain, CancellationToken token = default, string? group = null) =>
        (await SetAppAudioAsync(exe, name, enabled, gain, token, group).ConfigureAwait(false)).Apps;

    /// <summary>Apps with sound now and apps routed before, with the off-the-speakers setting ("apps.output.v1").</summary>
    public Task<AppAudioList> GetAppAudioAsync(CancellationToken token = default) =>
        RequestAsync("apps.list", EngineJsonContext.Default.AppAudioList, token);

    /// <summary>
    /// Like <see cref="SetAppAsync"/>, and with "apps.output.v1" marks the app to leave the speakers
    /// while it is captured (<paramref name="offSpeakers"/>).
    /// </summary>
    public Task<AppAudioList> SetAppAudioAsync(string exe, string? name, bool? enabled, double? gain, CancellationToken token = default, string? group = null, bool? offSpeakers = null) =>
        RequestAsync("apps.set", EngineJsonContext.Default.AppAudioList, token,
            JsonSerializer.SerializeToElement(new AppAudioRequest(exe, name, enabled, gain, group, offSpeakers), EngineJsonContext.Default.AppAudioRequest));

    /// <summary>Turns taking apps off the speakers on or off, or chooses the quiet output. Needs "apps.output.v1".</summary>
    public Task<AppAudioList> SetAppOutputAsync(AppOutputPatch patch, CancellationToken token = default) =>
        RequestAsync("apps.setOutput", EngineJsonContext.Default.AppAudioList, token,
            JsonSerializer.SerializeToElement(patch, EngineJsonContext.Default.AppOutputPatch));

    /// <summary>The mixer's channels: the soundboard, app groups and the second input. Needs "channels.v1".</summary>
    public Task<ChannelList> GetChannelsAsync(CancellationToken token = default) =>
        RequestAsync("channels.list", EngineJsonContext.Default.ChannelList, token);

    /// <summary>Each channel's peak since the last look, for meters. Needs "channels.v1".</summary>
    public async Task<IReadOnlyDictionary<string, float>> GetChannelLevelsAsync(CancellationToken token = default) =>
        (await RequestAsync("channels.levels", EngineJsonContext.Default.ChannelLevels, token).ConfigureAwait(false)).Levels;

    /// <summary>Changes one channel's level, mute, chain or name, or the second input's device. Needs "channels.v1".</summary>
    public Task<ChannelList> SetChannelAsync(ChannelPatch patch, CancellationToken token = default) =>
        RequestAsync("channels.set", EngineJsonContext.Default.ChannelList, token,
            JsonSerializer.SerializeToElement(patch, EngineJsonContext.Default.ChannelPatch));

    /// <summary>Adds an app group; the result's <see cref="ChannelList.Id"/> is its ID. Needs "channels.v1".</summary>
    public Task<ChannelList> AddChannelGroupAsync(string name, CancellationToken token = default) =>
        RequestAsync("channels.addGroup", EngineJsonContext.Default.ChannelList, token,
            JsonSerializer.SerializeToElement(new ChannelGroupRequest(Name: name), EngineJsonContext.Default.ChannelGroupRequest));

    /// <summary>Removes an app group; its apps go back to the default group. Needs "channels.v1".</summary>
    public Task<ChannelList> RemoveChannelGroupAsync(string id, CancellationToken token = default) =>
        RequestAsync("channels.removeGroup", EngineJsonContext.Default.ChannelList, token,
            JsonSerializer.SerializeToElement(new ChannelGroupRequest(Id: id), EngineJsonContext.Default.ChannelGroupRequest));
    /// <summary>Adds a mix of the user's own, with the voice alone in it; the result's <see cref="ChannelList.Id"/> is its ID. Needs "mixes.user.v1".</summary>
    public Task<ChannelList> AddMixAsync(string name, CancellationToken token = default) =>
        RequestAsync("mixes.add", EngineJsonContext.Default.ChannelList, token,
            JsonSerializer.SerializeToElement(new ChannelGroupRequest(Name: name), EngineJsonContext.Default.ChannelGroupRequest));

    /// <summary>Removes one of the user's mixes; its outputs stop. Needs "mixes.user.v1".</summary>
    public Task<ChannelList> RemoveMixAsync(string id, CancellationToken token = default) =>
        RequestAsync("mixes.remove", EngineJsonContext.Default.ChannelList, token,
            JsonSerializer.SerializeToElement(new ChannelGroupRequest(Id: id), EngineJsonContext.Default.ChannelGroupRequest));

    /// <summary>Changes one of the user's mixes: its name, mute, levels or outputs. Needs "mixes.user.v1".</summary>
    public Task<ChannelList> SetMixAsync(MixPatch patch, CancellationToken token = default) =>
        RequestAsync("mixes.set", EngineJsonContext.Default.ChannelList, token,
            JsonSerializer.SerializeToElement(patch, EngineJsonContext.Default.MixPatch));

    /// <summary>The ASIO drivers installed, such as ASIO4ALL or an interface's own. Needs "asio.choice.v1".</summary>
    public async Task<IReadOnlyList<string>> GetAsioDriversAsync(CancellationToken token = default) =>
        (await RequestAsync("asio.drivers", EngineJsonContext.Default.AsioDrivers, token).ConfigureAwait(false)).Drivers;

    /// <summary>
    /// Opens the control panel of the ASIO driver the input runs on, or else the one it tried
    /// or was given. Needs "asio.choice.v1".
    /// </summary>
    public Task<AsioPanel> OpenAsioPanelAsync(CancellationToken token = default) =>
        RequestAsync("asio.controlPanel", EngineJsonContext.Default.AsioPanel, token);

    /// <summary>Reopens the streams so the input tries its ASIO driver again. Needs "asio.choice.v1".</summary>
    public Task<AudioState> RetryAsioAsync(CancellationToken token = default) =>
        RequestAsync("asio.retry", EngineJsonContext.Default.AudioState, token);

    /// <summary>Opens the plugin's own editor window in the engine process.</summary>
    public Task<JsonElement> OpenPluginEditorAsync(string id, CancellationToken token = default) =>
        RequestAsync("plugins.openEditor", EngineJsonContext.Default.JsonElement, token,
            JsonSerializer.SerializeToElement(new PluginInstance(id), EngineJsonContext.Default.PluginInstance));

    /// <summary>
    /// Embeds the plugin's editor as a child of the app window <paramref name="parent"/> at
    /// (<paramref name="x"/>, <paramref name="y"/>) physical pixels in its client area. It stays
    /// hidden until placed with <see cref="PlacePluginEditorAsync"/>.
    /// </summary>
    public Task<PluginEditorSize> EmbedPluginEditorAsync(string id, nint parent, int x, int y, CancellationToken token = default) =>
        RequestAsync("plugins.embedEditor", EngineJsonContext.Default.PluginEditorSize, token,
            JsonSerializer.SerializeToElement(new PluginEmbed(id, (ulong)parent, x, y), EngineJsonContext.Default.PluginEmbed));

    /// <summary>Fits a resizable embedded editor to the given physical size; returns the size it took.</summary>
    public Task<PluginEditorSize> ResizePluginEditorAsync(string id, int width, int height, CancellationToken token = default) =>
        RequestAsync("plugins.resizeEditor", EngineJsonContext.Default.PluginEditorSize, token,
            JsonSerializer.SerializeToElement(new PluginEditorFit(id, width, height), EngineJsonContext.Default.PluginEditorFit));

    /// <summary>Moves an embedded editor, clips it to the visible part of its pane and shows or hides it.</summary>
    public Task<JsonElement> PlacePluginEditorAsync(string id, int x, int y, int clipX, int clipY, int clipWidth, int clipHeight, bool visible, CancellationToken token = default) =>
        RequestAsync("plugins.placeEditor", EngineJsonContext.Default.JsonElement, token,
            JsonSerializer.SerializeToElement(new PluginPlacement(id, x, y, clipX, clipY, clipWidth, clipHeight, visible), EngineJsonContext.Default.PluginPlacement));

    /// <summary>Closes the plugin's editor. With <paramref name="embeddedOnly"/>, only an editor embedded in the app.</summary>
    public Task<JsonElement> ClosePluginEditorAsync(string id, CancellationToken token = default, bool embeddedOnly = false) =>
        RequestAsync("plugins.closeEditor", EngineJsonContext.Default.JsonElement, token,
            JsonSerializer.SerializeToElement(new PluginEditorClose(id, embeddedOnly), EngineJsonContext.Default.PluginEditorClose));

    public async Task<IReadOnlyList<PluginParameter>> GetPluginParametersAsync(string id, CancellationToken token = default) =>
        (await RequestAsync("plugins.parameters", EngineJsonContext.Default.PluginParameterList, token,
            JsonSerializer.SerializeToElement(new PluginInstance(id), EngineJsonContext.Default.PluginInstance)).ConfigureAwait(false)).Parameters;

    /// <summary>Sets a normalized parameter value and returns the plugin's text for it.</summary>
    public async Task<string> SetPluginParameterAsync(string id, uint parameter, double value, CancellationToken token = default) =>
        (await RequestAsync("plugins.setParameter", EngineJsonContext.Default.PluginParameterText, token,
            JsonSerializer.SerializeToElement(new PluginParameterEdit(id, parameter, value), EngineJsonContext.Default.PluginParameterEdit)).ConfigureAwait(false)).Text;

    /// <summary>
    /// Fills <paramref name="into"/> with the latest spectra and stage meters.
    /// False when the engine has none (an older engine) or was mid-write.
    /// Cheap enough to call every display frame from the UI thread.
    /// </summary>
    public bool TryReadAnalysis(AnalysisSnapshot into) => _disposed == 0 && _analysis is { } reader && reader.Read(into);
    public bool TryReadHeadphoneAnalysis(AnalysisSnapshot into) => _disposed == 0 && _headphoneAnalysis is { } reader && reader.Read(into);

    private async Task PollMetersAsync()
    {
        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(50));
        ulong previous = ulong.MaxValue;
        try
        {
            while (await timer.WaitForNextTickAsync(_closing.Token).ConfigureAwait(false))
            {
                if (_meters?.Read() is { } meters && meters.Sequence != previous)
                {
                    previous = meters.Sequence;
                    AudioMetersChanged?.Invoke(this, meters);
                }
            }
        }
        catch (OperationCanceledException) { }
    }

    internal async Task<T> RequestAsync<T>(
        string method,
        JsonTypeInfo<T> resultType,
        CancellationToken cancellationToken,
        JsonElement? parameters = null)
    {
        ObjectDisposedException.ThrowIf(_disposed != 0, this);

        var id = Interlocked.Increment(ref _nextId);
        var completion = new TaskCompletionSource<JsonElement>(TaskCreationOptions.RunContinuationsAsynchronously);
        _pending[id] = completion;

        try
        {
            // Covers the gap where the connection died before this request was registered.
            if (_closing.IsCancellationRequested)
            {
                throw new EngineDisconnectedException("The engine connection is closed.");
            }

            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, _closing.Token);
            deadline.CancelAfter(TimeSpan.FromSeconds(15));
            await using var cancelRegistration = deadline.Token
                .Register(() => completion.TrySetCanceled(deadline.Token))
                .ConfigureAwait(false);

            await WriteRequestAsync(id, method, parameters, deadline.Token).ConfigureAwait(false);
            var result = await completion.Task.ConfigureAwait(false);

            return result.Deserialize(resultType)
                ?? throw new EngineException("invalid_response", $"The engine returned no result for '{method}'.");
        }
        finally
        {
            _pending.TryRemove(id, out _);
        }
    }

    private async Task WriteRequestAsync(long id, string method, JsonElement? parameters, CancellationToken cancellationToken)
    {
        var buffer = new ArrayBufferWriter<byte>(128);
        using (var json = new Utf8JsonWriter(buffer))
        {
            json.WriteStartObject();
            json.WriteNumber("id", id);
            json.WriteString("method", method);
            if (parameters is { } value)
            {
                json.WritePropertyName("params");
                value.WriteTo(json);
            }
            json.WriteEndObject();
        }
        // Older engines close the pipe on any request over 64 KiB. Check the
        // actual escaped line, including the envelope, before writing any of it.
        if (method == "presets.import" && buffer.WrittenCount > 64 * 1024
            && Info.Capabilities?.Contains(PresetDocuments.LargeCapability) != true)
        {
            throw new EngineException("invalid_params", "Restart yap with the updated engine to import large presets.");
        }
        buffer.Write("\n"u8);

        await _writeLock.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            await _pipe.WriteAsync(buffer.WrittenMemory, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception error) when (error is IOException or ObjectDisposedException)
        {
            throw new EngineDisconnectedException("The engine connection was lost while sending a request.", error);
        }
        finally
        {
            _writeLock.Release();
        }
    }

    private async Task ReadLoopAsync()
    {
        Exception? failure = null;
        try
        {
            using var reader = new StreamReader(_pipe, Encoding.UTF8, detectEncodingFromByteOrderMarks: false, leaveOpen: true);
            while (await reader.ReadLineAsync(_closing.Token).ConfigureAwait(false) is { } line)
            {
                if (line.Length > 0)
                {
                    HandleMessage(line);
                }
            }
        }
        catch (OperationCanceledException)
        {
            // Local dispose.
        }
        catch (Exception error) when (error is IOException or ObjectDisposedException or JsonException)
        {
            failure = error;
        }

        var closedLocally = _closing.IsCancellationRequested;
        await _closing.CancelAsync().ConfigureAwait(false);

        var disconnected = new EngineDisconnectedException("The engine connection was closed.", failure);
        foreach (var pending in _pending.Values)
        {
            pending.TrySetException(disconnected);
        }

        if (!closedLocally)
        {
            Disconnected?.Invoke(this, EventArgs.Empty);
        }
    }

    private void HandleMessage(string line)
    {
        using var document = JsonDocument.Parse(line);
        var root = document.RootElement;

        if (root.TryGetProperty("event", out var eventName))
        {
            if (!root.TryGetProperty("data", out var data)) { return; }
            if (eventName.ValueEquals(EngineProtocol.DevicesChanged)
                && data.Deserialize(EngineJsonContext.Default.DeviceList) is { } devices)
            {
                DevicesChanged?.Invoke(this, devices);
            }
            else if (eventName.ValueEquals("audio.state")
                && data.Deserialize(EngineJsonContext.Default.AudioState) is { } state)
            {
                AudioStateChanged?.Invoke(this, state);
            }
            else if (eventName.ValueEquals("audio.meters")
                && data.Deserialize(EngineJsonContext.Default.AudioMeters) is { } meters)
            {
                AudioMetersChanged?.Invoke(this, meters);
            }
            else if (eventName.ValueEquals("plugins.parameters")
                && data.Deserialize(EngineJsonContext.Default.PluginParametersChanged) is { } parameters)
            {
                PluginParametersChanged?.Invoke(this, parameters);
            }
            else if (eventName.ValueEquals("plugins.editor")
                && data.Deserialize(EngineJsonContext.Default.PluginEditorChanged) is { } editor)
            {
                PluginEditorChanged?.Invoke(this, editor);
            }
            else if (eventName.ValueEquals("plugins.editorSize")
                && data.Deserialize(EngineJsonContext.Default.PluginEditorResized) is { } resized)
            {
                PluginEditorResized?.Invoke(this, resized);
            }
            // Unknown events are ignored so newer engines can add them freely.
            return;
        }

        if (!root.TryGetProperty("id", out var idElement)
            || idElement.ValueKind != JsonValueKind.Number
            || !_pending.TryGetValue(idElement.GetInt64(), out var completion))
        {
            return;
        }

        if (root.TryGetProperty("error", out var errorElement)
            && errorElement.Deserialize(EngineJsonContext.Default.ErrorBody) is { } error)
        {
            completion.TrySetException(new EngineException(error.Code, error.Message));
        }
        else if (root.TryGetProperty("result", out var result))
        {
            // The document is disposed when this method returns.
            completion.TrySetResult(result.Clone());
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        await _closing.CancelAsync().ConfigureAwait(false);
        await _pipe.DisposeAsync().ConfigureAwait(false);
        await _readLoop.ConfigureAwait(false);
        await _meterLoop.ConfigureAwait(false);
        _meters?.Dispose();
        _analysis?.Dispose();
        _headphoneAnalysis?.Dispose();
        _closing.Dispose();
        _writeLock.Dispose();
    }
}
