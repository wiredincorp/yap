using System.Text.Json.Serialization;

namespace MicChain.EngineClient;

// Mirrors the engine's control protocol, version 2 (engine/micchain-engine/src/protocol.rs
// and docs/ARCHITECTURE.md). Keep the two sides in step.

public static class EngineProtocol
{
    /// <summary>The protocol version this client speaks.</summary>
    public const int Version = 2;

    /// <summary>Pipe name without the <c>\\.\pipe\</c> prefix.</summary>
    public static string DefaultPipeName
    {
        get
        {
            using var process = System.Diagnostics.Process.GetCurrentProcess();
            return $"MicChain.Engine.v2.s{process.SessionId}";
        }
    }

    internal const string EngineHello = "engine.hello";
    internal const string DevicesList = "devices.list";
    internal const string DevicesChanged = "devices.changed";
}

public sealed record EngineInfo(string Engine, string Version, int Protocol, uint Pid, string[]? Capabilities = null);

public enum DataFlow
{
    Capture,
    Render,
}

public sealed record MixFormat(int SampleRate, int Channels, int BitsPerSample, bool Float);

/// <summary>
/// Shared-mode engine periods in frames of the mix format. <see cref="MinFrames"/> is the
/// smallest buffer the device driver allows a shared-mode client to request.
/// </summary>
public sealed record SharedPeriod(int DefaultFrames, int FundamentalFrames, int MinFrames, int MaxFrames);

public sealed record AudioDevice(
    string Id,
    string Name,
    DataFlow Flow,
    bool IsDefault,
    bool IsDefaultCommunications,
    MixFormat? MixFormat,
    SharedPeriod? SharedPeriod);

public sealed record DeviceList(IReadOnlyList<AudioDevice> Devices);

public enum AudioStatus { Stopped, Running, Recovering }

/// <summary>
/// Whether yap chooses the engine options or the user does. Auto runs fixed
/// options that adapt to the devices; the stored ones are kept for Custom.
/// Engines without "audio.engine.v1" have no presets.
/// </summary>
public enum EnginePreset
{
    [JsonStringEnumMemberName("auto")] Auto,
    [JsonStringEnumMemberName("custom")] Custom,
}

/// <summary>
/// Which of the ASIO driver's buffer sizes the input asks for. Smaller is less delay; too small
/// and the input clicks. Engines with "asio.buffer.v1".
/// </summary>
public enum AsioBuffer
{
    /// <summary>The driver's smallest size.</summary>
    [JsonStringEnumMemberName("lowest")] Lowest,
    /// <summary>The size the interface's own control panel is set to; the default.</summary>
    [JsonStringEnumMemberName("balanced")] Balanced,
    /// <summary>The driver's largest size.</summary>
    [JsonStringEnumMemberName("safe")] Safe,
}

/// <summary>
/// The input's ASIO buffer: the sizes the driver offers (in samples; a <paramref name="Granularity"/>
/// of -1 means powers of two), the <paramref name="Choice"/> and the <paramref name="Frames"/> it
/// asked for, and the next choice that is a longer buffer, if any.
/// </summary>
public sealed record AsioBufferState(int Min, int Preferred, int Max, int Granularity, AsioBuffer Choice, int Frames,
    AsioBuffer? StepUp = null);

/// <summary>How the delay to a virtual cable is worked out.</summary>
public enum CableDelay
{
    /// <summary>The cable counts as one of its periods.</summary>
    [JsonStringEnumMemberName("estimate")] Estimate,
    /// <summary>yap records the cable's other side and finds its output there.</summary>
    [JsonStringEnumMemberName("measure")] Measure,
}

/// <summary>
/// Which of the input device's channels the microphone path takes, before the effects.
/// Engines with "audio.inputChannels.v1" have it; on a device with one channel every mode
/// sounds the same.
/// </summary>
public enum InputChannels
{
    /// <summary>One input on both sides: <see cref="AudioSettings.CaptureChannel"/>, or the first.</summary>
    [JsonStringEnumMemberName("mono")] Mono,
    /// <summary>The first two inputs averaged, on both sides.</summary>
    [JsonStringEnumMemberName("mix")] Mix,
    /// <summary>The first two inputs as they are, left and right.</summary>
    [JsonStringEnumMemberName("stereo")] Stereo,
}

/// <summary>
/// Where the monitor hears the microphone from (roadmap L3). The stream always gets the
/// whole chain; this changes only what you hear. Engines with "audio.monitorTap.v1".
/// </summary>
public enum MonitorTap
{
    /// <summary>After every effect, with the stream's delay. The default.</summary>
    [JsonStringEnumMemberName("fullChain")] FullChain,
    /// <summary>Before the first effect that adds delay (a plugin reporting latency).</summary>
    [JsonStringEnumMemberName("skipSlow")] SkipSlow,
    /// <summary>The microphone before any effect.</summary>
    [JsonStringEnumMemberName("micOnly")] MicOnly,
}

/// <param name="CaptureChannel">The 0-based input <see cref="InputChannels.Mono"/> takes; null for the first.</param>
/// <param name="LowLatency">
/// The engine options (<paramref name="LowLatency"/> to <paramref name="CableDelay"/>) are the
/// stored Custom ones; under <see cref="EnginePreset.Auto"/> the engine runs its own.
/// </param>
public sealed record AudioSettings(bool Enabled, string? CaptureDeviceId, string? RenderDeviceId,
    int? CaptureChannel, float GainDb, bool Muted, bool LowLatency, ChainConfig? Chain = null, bool MonitorEnabled = false, string? MonitorDeviceId = null,
    bool ExclusiveCapture = false, bool ExclusiveRender = false, bool Asio = true,
    EnginePreset? EnginePreset = null, float MarginMs = 1, CableDelay CableDelay = CableDelay.Estimate,
    string? CaptureDeviceName = null, string? RenderDeviceName = null, string? MonitorDeviceName = null,
    string? AsioDriver = null, bool AsioLongBuffer = false, HeadphoneSettings? Headphones = null,
    InputChannels InputChannels = InputChannels.Mono, bool GainLock = false, HeldLevel? GainLockLevel = null,
    AsioBuffer AsioBuffer = AsioBuffer.Balanced,
    MonitorTap MonitorTap = MonitorTap.FullChain);

/// <summary>The Windows level (0 to 1) the gain lock holds on input <paramref name="DeviceId"/>.</summary>
public sealed record HeldLevel(string DeviceId, float Level);

/// <summary>
/// What the gain lock is doing. <paramref name="DeviceId"/> is the input it watches, null while
/// it does not run; <paramref name="Level"/> is the Windows level it holds (0 to 1), once read;
/// <paramref name="Restores"/> counts the times it put the level back since it started, the last
/// one from <paramref name="LastRestoredFrom"/>. Engines with "audio.gainLock.v1".
/// </summary>
public sealed record GainLockState(string? DeviceId = null, float? Level = null, uint Restores = 0,
    float? LastRestoredFrom = null, string? Error = null);

/// <param name="RouteWindowsOutput">The engine makes the source the Windows default output while the path runs.</param>
/// <param name="WindowsOutputMoved">Set while the engine has moved the Windows output to the source.</param>
public sealed record HeadphoneSettings(bool Enabled, string? SourceDeviceId, string? OutputDeviceId,
    string? SourceDeviceName, string? OutputDeviceName, float GainDb, ChainConfig Chain,
    bool RouteWindowsOutput = false, MovedWindowsOutput? WindowsOutputMoved = null);

/// <summary>Where Windows played before the engine moved its output to <paramref name="Source"/>.</summary>
public sealed record MovedWindowsOutput(string Source, string? Everything, string? Communications);

/// <param name="RouteWindowsOutput">Null leaves the setting as it is (older engines do not know it).</param>
public sealed record HeadphoneConfiguration(bool Enabled, string? SourceDeviceId, string? OutputDeviceId, float GainDb,
    bool? RouteWindowsOutput = null);

public sealed record HeadphoneState(AudioStatus Status, string? Error, PassthroughInfo? Streams);

/// <summary>
/// A saved device that is not the one in use: it is not connected, or several connected
/// devices have its name. <paramref name="Role"/> is "capture", "render" or "monitor";
/// <paramref name="Message"/> is ready to show. Only an input falls back to the Windows default.
/// </summary>
public sealed record DeviceFallback(string Role, string? SavedName, bool Ambiguous, string Message);

/// <summary>
/// A complete configuration. Null device IDs follow the Windows defaults.
/// The engine options are left as they are unless they are set. Send
/// <paramref name="EnginePreset"/>, <paramref name="MarginMs"/> and <paramref name="CableDelay"/>
/// only to engines with "audio.engine.v1", and <paramref name="InputChannels"/> only to engines
/// with "audio.inputChannels.v1". Without <paramref name="InputChannels"/>, a changed
/// <paramref name="CaptureChannel"/> means that input alone, and null every input.
/// Send <paramref name="GainLock"/> only to engines with "audio.gainLock.v1",
/// <paramref name="AsioBuffer"/> only to engines with "asio.buffer.v1", and
/// <paramref name="MonitorTap"/> only to engines with "audio.monitorTap.v1".
/// </summary>
public sealed record AudioConfiguration(string? CaptureDeviceId, string? RenderDeviceId,
    int? CaptureChannel, float GainDb, bool Muted, bool LowLatency, bool MonitorEnabled = false, string? MonitorDeviceId = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? ExclusiveCapture = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? ExclusiveRender = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Asio = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] EnginePreset? EnginePreset = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] float? MarginMs = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] CableDelay? CableDelay = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? AsioDriver = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? AsioLongBuffer = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] InputChannels? InputChannels = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? GainLock = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] AsioBuffer? AsioBuffer = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] MonitorTap? MonitorTap = null);

/// <param name="Exclusive">yap has the endpoint to itself, without the Windows mixer.</param>
/// <param name="AsioDriver">The ASIO driver the input runs on, if any.</param>
/// <param name="AsioFallback">Why the input's ASIO driver was not used.</param>
/// <param name="AsioTried">The ASIO driver that was tried and not used.</param>
/// <param name="AsioBuffer">The ASIO driver's buffer sizes, whenever the input opened one.</param>
/// <param name="CableRecording">For a virtual cable, the endpoint ID of its recording side.</param>
/// <param name="ExclusiveFallback">Why exclusive mode was asked for but the stream is shared.</param>
public sealed record StreamInfo(string DeviceId, string DeviceName, int SampleRate, int Channels,
    int PeriodFrames, int BufferFrames, float StreamLatencyMs, bool NativeFormat, bool Exclusive = false,
    string? AsioDriver = null, string? AsioFallback = null, string? CableRecording = null, string? ExclusiveFallback = null,
    string? AsioTried = null, AsioBufferState? AsioBuffer = null);

public sealed record PassthroughInfo(StreamInfo Capture, StreamInfo Render, int SampleRate, int TargetBufferFrames);

public sealed record AudioState(AudioStatus Status, string? Error, AudioSettings Settings, PassthroughInfo? Streams, string? MonitorError = null,
    IReadOnlyList<PluginStatus>? Plugins = null, string? PluginsSuspended = null, uint PluginLatencySamples = 0,
    IReadOnlyList<DeviceFallback>? DeviceFallbacks = null, HeadphoneState? Headphones = null,
    GainLockState? GainLock = null, uint EffectLatencySamples = 0);

/// <summary>
/// How one plugin effect in the chain is doing. <paramref name="Quarantined"/>: the instance
/// crashed and is turned off while the rest of the chain keeps running; <paramref name="Error"/>
/// says what happened. Retry it with <see cref="EngineConnection.RetryPluginAsync"/>.
/// Engines without "plugins.quarantine.v1" never send it.
/// </summary>
public sealed record PluginStatus(string Id, bool Loaded, string? Error, uint LatencySamples, bool Quarantined = false);

/// <summary>A VST3 plugin instance in the chain. State stays in the engine.</summary>
public sealed record PluginRef
{
    /// <summary>Instance ID, chosen by the client when the effect is added.</summary>
    public string Id { get; init; } = string.Empty;
    public string Path { get; init; } = string.Empty;
    public string ClassId { get; init; } = string.Empty;
    public string Name { get; init; } = string.Empty;
    public string Vendor { get; init; } = string.Empty;
}

/// <summary>
/// One parameter of a hosted plugin. Values are normalized, 0 to 1.
/// <paramref name="Steps"/> names each step (0 to <paramref name="StepCount"/>) of a
/// list parameter with up to 128 steps, and <paramref name="Unit"/> is the group the
/// plugin files it under ("Band 1"); older engines send neither.
/// </summary>
public sealed record PluginParameter(uint Id, string Title, string Units, int StepCount, double DefaultValue,
    double Value, string Text, bool ReadOnly, bool Hidden, bool Bypass, bool CanAutomate,
    bool IsList = false, IReadOnlyList<string>? Steps = null, string Unit = "");

public sealed record PluginParameterList(IReadOnlyList<PluginParameter> Parameters);

/// <summary>How a plugin's editor fit inside yap the first time it was shown.</summary>
public sealed record FirstEditorFit(bool Fits, double Zoom, bool Resizable, int Width, int Height);

/// <summary>
/// What yap saw the first time it loaded a plugin class: load time, latency, bus layout and
/// whether its editor fit. <paramref name="Summary"/> is one line ready to show.
/// Engines with "plugins.compat.v1".
/// </summary>
public sealed record PluginCompatibility(string Path, string ClassId, string Name, string Vendor,
    long FirstLoaded, string EngineVersion, uint LoadMs, uint? ProbeMs, string Layout,
    uint? LatencySamples, uint? LatencyRate, FirstEditorFit? Editor, string Summary);

public sealed record PluginCompatibilityList(IReadOnlyList<PluginCompatibility> Plugins);

/// <summary>
/// What listening to the output cable's recording side has found: moments yap played sound
/// that arrived there (<paramref name="Heard"/>) or did not (<paramref name="Missed"/>).
/// Counts only grow, so compare two answers. Engines with "cable.check.v1".
/// </summary>
public sealed record CableHearing(bool Checking, ulong Heard, ulong Missed, float? DelayMs, string Recording);

/// <summary>
/// Where the running path's delay comes from (engines with "audio.delay.v1"). The path's parts,
/// <paramref name="InputMs"/> + <paramref name="MarginMs"/> + <paramref name="OutputBufferMs"/> +
/// <paramref name="OutputMs"/>, add up to <paramref name="PathMs"/>, the meters' latency;
/// <paramref name="TotalMs"/> adds the effects. It leaves out Windows' rate conversion
/// (<paramref name="Converted"/>) and the receiving app's own buffer.
/// </summary>
/// <param name="Measured">PathMs comes from the devices' timestamps, not from buffer sizes.</param>
/// <param name="InputMs">A capture packet filling up, the driver and the wake-up.</param>
/// <param name="MarginMs">Kept beyond the worst case the pacing has seen.</param>
/// <param name="OutputBufferMs">yap's queue and the output's Windows buffer, apart from the margin.</param>
/// <param name="OutputMs">After the Windows buffer: the device's mixer and driver, or on a cable, the time to its recording side.</param>
/// <param name="Cable">The output is a virtual cable, so OutputMs is the cable's share.</param>
/// <param name="CableMeasured">The cable's share was corrected by recording its other side; otherwise it is an estimate.</param>
public sealed record DelayBreakdown(float TotalMs, int SampleRate, float PathMs, bool Measured, float InputMs, float MarginMs,
    float OutputBufferMs, float OutputMs, bool Cable, bool CableMeasured, float EffectsMs, IReadOnlyList<EffectDelay> Effects, bool Converted);

/// <summary>One effect's share of the delay: a plugin's reported latency, or noise suppression's none.</summary>
public sealed record EffectDelay(EffectKind Kind, string Name, float Ms, string? Id = null);

/// <summary>
/// "Talk for 5 seconds": how loud the microphone was while you talked, before any effect.
/// <paramref name="SpeechPeakDb"/> is the typical peak while talking and
/// <paramref name="LoudestDb"/> the loudest, both in dBFS; the first is null when too little
/// talking was heard. <paramref name="Progress"/> runs 0 to 1 while
/// <paramref name="Measuring"/>. Engines with "level.check.v1".
/// </summary>
public sealed record LevelReading(bool Measuring, float Progress, uint VoicedMs, float? SpeechPeakDb,
    float? LoudestDb, float? FloorDb, string? Error);

internal sealed record LevelCheckRequest(bool Start);

/// <summary>
/// A sound check: a few seconds of the processed microphone, recorded and then played on the
/// monitor, or on the Windows default output while monitoring is off. <paramref name="Phase"/> is
/// idle, recording, waiting (for the monitor to open), playing, done or stopped;
/// <paramref name="Position"/> is how far recording or playback is, in seconds. Engines with
/// "soundCheck.v1".
/// </summary>
public sealed record SoundCheckState(string Phase, double Seconds, double Position, float? PeakDb, string? Output, string? Error);

internal sealed record SoundCheckStart(double Seconds);

/// <summary>A soundboard sound playing, and how far it is (0 to 1).</summary>
public sealed record SoundPlaying(string Id, float Progress);

/// <summary>
/// The soundboard: what plays, its volume (linear) and whether audio runs, which sounds
/// need. Engines with "soundboard.v1".
/// </summary>
public sealed record SoundboardState(IReadOnlyList<SoundPlaying> Playing, float Volume, bool Running);

internal sealed record SoundPlayRequest(string Id, string Path, double StartMs, double? EndMs, double Gain);
internal sealed record SoundStopRequest(string? Id);
internal sealed record SoundVolumeRequest(double Volume);

/// <summary>
/// An app for app audio: one with sound on an output now, or one routed before. While
/// <paramref name="Enabled"/>, its sound goes into the microphone whenever it runs and
/// audio does; <paramref name="Capturing"/> says it does now. <paramref name="Path"/> is the
/// executable, for its icon, when the engine has seen it. Engines with "apps.audio.v1".
/// With "apps.output.v1", <paramref name="OffSpeakers"/> says the user marked it to leave the
/// speakers while it is captured, <paramref name="SpeakersOff"/> that it plays to the quiet
/// output now, and <paramref name="OutputError"/> why its output couldn't be changed.
/// </summary>
public sealed record AppAudioInfo(string Exe, string Name, bool Running, bool Active, bool Enabled, float Gain,
    bool Capturing, string? Error, float Level, string? Path = null, string? Group = null,
    bool OffSpeakers = false, bool SpeakersOff = false, string? OutputError = null);

/// <summary>The apps, and with "apps.output.v1" the setting that takes them off the speakers.</summary>
public sealed record AppAudioList(IReadOnlyList<AppAudioInfo> Apps, AppOutputState? Output = null);

/// <summary>
/// Taking apps off the speakers (engines with "apps.output.v1"): while <paramref name="Enabled"/>,
/// each app marked off the speakers is sent to the quiet output (<paramref name="DeviceId"/>, a
/// device nobody listens to) while it is captured, so it is heard only through its channel. It
/// uses Windows' undocumented per-app output setting: <paramref name="Available"/> turns false,
/// with <paramref name="Error"/>, when Windows no longer offers it. <paramref name="Problem"/> says
/// why nothing moves while it is on (no device, a missing one, or one that is heard).
/// <paramref name="Moved"/> lists the apps off the speakers now.
/// </summary>
public sealed record AppOutputState(bool Enabled, string? DeviceId, string? DeviceName, bool Available,
    string? Problem, string? Error, IReadOnlyList<string> Moved);

internal sealed record AppAudioRequest(string Exe, string? Name, bool? Enabled, double? Gain,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Group = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? OffSpeakers = null);

/// <summary>A change to <see cref="AppOutputState"/>; null fields stay. An empty device clears it.</summary>
public sealed record AppOutputPatch(
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Enabled = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? DeviceId = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? DeviceName = null);

/// <summary>What a channel of the mixer carries. Engines with "channels.v1".</summary>
public enum ChannelKind
{
    [JsonStringEnumMemberName("soundboard")] Soundboard,
    /// <summary>A group of apps: the default one or one the user added.</summary>
    [JsonStringEnumMemberName("apps")] Apps,
    /// <summary>The second input: another recording device.</summary>
    [JsonStringEnumMemberName("input")] Input,
}

/// <summary>
/// How long the second input's sound waits before it plays: shorter is heard sooner, longer
/// rides out its clock drifting from the microphone's. Steady is the safe default.
/// </summary>
public enum InputBuffer
{
    [JsonStringEnumMemberName("quick")] Quick,
    [JsonStringEnumMemberName("balanced")] Balanced,
    [JsonStringEnumMemberName("steady")] Steady,
}

/// <summary>
/// A channel of the mixer: the soundboard, a group of apps or the second input, with a level
/// (linear, 0 to 4), a mute, its own chain of built-in effects and its peak since the last look.
/// <paramref name="Monitored"/> channels are heard on the monitor too. The second input also has
/// its on switch, device, buffer, whether it records now and why not. Engines with "channels.v1".
/// Engines with "mixes.v1" also give its level in the stream and in the monitor (0 to 1, after
/// its own level): <paramref name="Stream"/> and <paramref name="Monitor"/>.
/// </summary>
public sealed record ChannelInfo(string Id, ChannelKind Kind, string Name, float Level, bool Muted, ChainConfig Chain,
    bool Monitored, float Peak, bool? Enabled = null, string? DeviceId = null, string? DeviceName = null,
    InputBuffer? Buffer = null, int? BufferMs = null, bool? Running = null, string? Error = null,
    float? Stream = null, float? Monitor = null);

/// <summary>The mic's level in the stream and in the monitor, 0 to 1. Engines with "mixes.v1".</summary>
public sealed record MicMix(float Stream, float Monitor);

/// <summary>
/// The channels, whether audio runs, the ID of a group or mix just added, (engines with
/// "mixes.v1") the mic's level in each mix, and (engines with "mixes.user.v1") the user's own mixes.
/// </summary>
public sealed record ChannelList(IReadOnlyList<ChannelInfo> Channels, bool Running, string? Id = null, MicMix? Mic = null,
    IReadOnlyList<UserMixInfo>? Mixes = null);

/// <summary>
/// One of the user's own mixes, besides the stream and the monitor (engines with "mixes.user.v1"):
/// the mic's level in it and each channel's by channel ID (0 to 1; a channel not listed is not in
/// it), whether it is muted, and the outputs it plays on.
/// </summary>
public sealed record UserMixInfo(string Id, string Name, bool Muted, float Mic,
    IReadOnlyDictionary<string, float> Levels, IReadOnlyList<MixOutputInfo> Outputs);

/// <summary>
/// An output of a user's mix: whether it plays now, why not, its measured delay, and for a virtual
/// cable the endpoint ID of the recording device apps pick to hear the mix.
/// </summary>
public sealed record MixOutputInfo(string DeviceId, string? DeviceName, bool Running, string? Error = null,
    float? LatencyMs = null, string? RecordingId = null);

/// <summary>A device a user's mix plays on, by ID, with its name for when it is missing.</summary>
public sealed record MixDevice(string DeviceId,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? DeviceName = null);

/// <summary>
/// A change to one of the user's mixes; null fields are left alone. <paramref name="Levels"/>
/// changes only the channels it names; <paramref name="Outputs"/> replaces the list.
/// </summary>
public sealed record MixPatch(string Id,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Name = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Muted = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] double? Mic = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] IReadOnlyDictionary<string, double>? Levels = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] IReadOnlyList<MixDevice>? Outputs = null);

/// <summary>Each channel's peak since the last look, by ID: for meters.</summary>
public sealed record ChannelLevels(IReadOnlyDictionary<string, float> Levels);

/// <summary>
/// A change to one channel; null fields are left alone. <paramref name="Stream"/> and
/// <paramref name="Monitor"/> (0 to 1) need "mixes.v1"; the ID "mic" takes only those two.
/// </summary>
public sealed record ChannelPatch(string Id,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Name = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] double? Level = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Muted = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] ChainConfig? Chain = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Enabled = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? DeviceId = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? DeviceName = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] InputBuffer? Buffer = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] double? Stream = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] double? Monitor = null);

internal sealed record ChannelGroupRequest(
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Id = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Name = null);

/// <summary>The text behind "Copy diagnostics". Engines with "diagnostics.v1".</summary>
public sealed record DiagnosticsReport(string Text);

/// <summary>The ASIO drivers registered in Windows, by name.</summary>
public sealed record AsioDrivers(IReadOnlyList<string> Drivers);

/// <summary>Whose control panel opened, and whether that driver is running yap's input.</summary>
public sealed record AsioPanel(string Driver, bool Running);

/// <summary>Values a plugin's own editor changed; <see cref="Reset"/> means fetch the list again.</summary>
public sealed record PluginParameterValue(uint ParamId, double Value, string Text);
public sealed record PluginParametersChanged(string Id, IReadOnlyList<PluginParameterValue>? Values = null, bool Reset = false);
public sealed record PluginEditorChanged(string Id, bool Open, bool Embedded = false);

/// <summary>An embedded plugin editor's size in physical pixels.</summary>
/// <param name="Zoom">How far it was scaled down to fit; 1 is its own size.</param>
/// <param name="Fits">All of it fits the space last asked for.</param>
public sealed record PluginEditorSize(int Width, int Height, bool Resizable = false, double Zoom = 1, bool Fits = true);
public sealed record PluginEditorResized(string Id, int Width, int Height);
internal sealed record PluginEmbed(string Id, ulong Parent, int X, int Y);
internal sealed record PluginPlacement(string Id, int X, int Y, int ClipX, int ClipY, int ClipWidth, int ClipHeight, bool Visible);

internal sealed record PluginInstance(string Id);
internal sealed record PluginEditorClose(string Id, bool Embedded);
internal sealed record PluginEditorFit(string Id, int Width, int Height);
internal sealed record PluginParameterEdit(string Id, uint ParamId, double Value);
internal sealed record PluginParameterText(string Text);

public sealed record AudioMeters(ulong CaptureFrames, ulong RenderFrames, ulong CaptureGlitches,
    ulong DroppedFrames, ulong Underruns, ulong UnderrunFrames, uint BufferedFrames,
    float InputPeak, float OutputPeak, float LatencyMs, ulong ChainUpdates = 0, bool Running = true, ulong Sequence = 0);

[JsonConverter(typeof(EffectKindConverter))]
public enum EffectKind { Gain, HighPass, Equalizer, Gate, Compressor, Limiter, Plugin, NoiseSuppression }

public sealed record EffectConfig
{
    public EffectKind Kind { get; init; }
    public bool Enabled { get; init; } = true;
    public float GainDb { get; init; }
    public float FrequencyHz { get; init; } = 80;
    public float Q { get; init; } = 0.707f;
    public float ThresholdDb { get; init; } = -45;
    public float Ratio { get; init; } = 3;
    public float AttackMs { get; init; } = 10;
    public float ReleaseMs { get; init; } = 100;
    public float CeilingDb { get; init; } = -1;
    /// <summary>High-pass steepness in dB/octave; one of <see cref="EqLimits.Slopes"/>.</summary>
    public float SlopeDb { get; init; } = 12;
    /// <summary>Compressor soft knee in dB; 0 is a hard knee.</summary>
    public float KneeDb { get; init; }
    /// <summary>Compressor wet share in percent.</summary>
    public float Mix { get; init; } = 100;
    /// <summary>
    /// Gate attenuation while closed, or the most noise suppression takes away,
    /// in dB; -100 closes the gate fully or removes all the noise it can.
    /// </summary>
    public float RangeDb { get; init; } = -100;
    /// <summary>How long the gate stays open after the level falls, in ms.</summary>
    public float HoldMs { get; init; }
    /// <summary>
    /// Noise suppression runs RNNoise inline: more removal around words for about
    /// 20 ms of delay. Off (the default) adds no delay, and is left out of the
    /// JSON so engines without inline mode read the chain as before.
    /// </summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public bool Inline { get; init; }
    /// <summary>
    /// Noise suppression runs DeepFilterNet ("High quality"): better removal of
    /// noise that overlaps the voice, for more CPU and about 55 ms of delay. Wins
    /// over <see cref="Inline"/>. Engines with "chain.noiseSuppression.highQuality.v1".
    /// Left out when off, so older engines and saved chains read the same.
    /// </summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public bool HighQuality { get; init; }
    /// <summary>
    /// Gate only: open only while RNNoise hears a voice, from the noise
    /// suppression before the gate or else the gate's own voice check. Engines
    /// with "chain.voiceGate.v1". Left out when off, so older engines and
    /// chains saved before it read the same.
    /// </summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public bool VoiceAware { get; init; }
    /// <summary>
    /// Equalizer bands; empty is flat. Null means the single bell described by
    /// <see cref="FrequencyHz"/>, <see cref="GainDb"/> and <see cref="Q"/> (older presets).
    /// </summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<EqBand>? Bands { get; init; }
    /// <summary>Equalizer only: level of the whole EQ, such as a headphone correction's preamp.</summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public float OutputDb { get; init; }
    /// <summary>A name of its own, such as the headphones a correction is for.</summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public string? Label { get; init; }
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public PluginRef? Plugin { get; init; }

    // Value equality including the band list: the editor compares engine
    // state with what it applied, and a reference comparison of Bands would
    // rebuild the editor on every state refresh.
    public bool Equals(EffectConfig? other) =>
        other is not null && Kind == other.Kind && Enabled == other.Enabled
        && GainDb.Equals(other.GainDb) && FrequencyHz.Equals(other.FrequencyHz) && Q.Equals(other.Q)
        && ThresholdDb.Equals(other.ThresholdDb) && Ratio.Equals(other.Ratio) && AttackMs.Equals(other.AttackMs)
        && ReleaseMs.Equals(other.ReleaseMs) && CeilingDb.Equals(other.CeilingDb) && Plugin == other.Plugin
        && SlopeDb.Equals(other.SlopeDb) && KneeDb.Equals(other.KneeDb) && Mix.Equals(other.Mix)
        && RangeDb.Equals(other.RangeDb) && HoldMs.Equals(other.HoldMs) && Inline == other.Inline
        && OutputDb.Equals(other.OutputDb) && Label == other.Label
        && HighQuality == other.HighQuality && VoiceAware == other.VoiceAware
        && (Bands is null ? other.Bands is null : other.Bands is not null && Bands.SequenceEqual(other.Bands));

    public override int GetHashCode() =>
        HashCode.Combine(Kind, Enabled, GainDb, FrequencyHz, Q, ThresholdDb, HashCode.Combine(Ratio, Inline),
            HashCode.Combine(AttackMs, ReleaseMs, CeilingDb, Plugin, Bands?.Count, SlopeDb, KneeDb, HashCode.Combine(Mix, VoiceAware, HighQuality)));

    /// <summary>The bands an equalizer runs, with older single-bell settings expressed as one band.</summary>
    public IReadOnlyList<EqBand> EffectiveBands() =>
        Bands ?? [new EqBand { Shape = EqShape.Bell, FrequencyHz = FrequencyHz, GainDb = GainDb, Q = Q }];
}

/// <summary>Band limits; they match <c>MAX_EQ_BANDS</c>, <c>CUT_SLOPES</c> and the validation in chain.rs.</summary>
public static class EqLimits
{
    public const int MaxBands = 16;
    public const float MaxGainDb = 30;
    public const float MinQ = 0.1f, MaxQ = 40;
    public const float MaxRangeDb = 30;
    public const float MinThresholdDb = -80;
    public static readonly float[] Slopes = [6, 12, 18, 24, 36, 48];
}

[JsonConverter(typeof(EqShapeConverter))]
public enum EqShape { Bell, LowShelf, HighShelf, LowCut, HighCut, Notch, BandPass, TiltShelf }

public sealed record EqBand
{
    public EqShape Shape { get; init; }
    public bool Enabled { get; init; } = true;
    public float FrequencyHz { get; init; } = 1000;
    public float GainDb { get; init; }
    public float Q { get; init; } = 1;
    /// <summary>Steepness of a cut band in dB/octave; one of <see cref="EqLimits.Slopes"/>.</summary>
    public float SlopeDb { get; init; } = 12;
    /// <summary>
    /// Dynamic EQ: how far the gain moves once the band's own level passes
    /// <see cref="ThresholdDb"/>. Negative turns loud parts down; 0 is static.
    /// </summary>
    public float RangeDb { get; init; }
    public float ThresholdDb { get; init; } = -30;
    /// <summary>Cut, notch and band-pass filters have no gain parameter.</summary>
    [JsonIgnore]
    public bool HasGain => Shape is EqShape.Bell or EqShape.LowShelf or EqShape.HighShelf or EqShape.TiltShelf;
    [JsonIgnore]
    public bool HasSlope => Shape is EqShape.LowCut or EqShape.HighCut;
    /// <summary>Bell and shelf bands can be dynamic.</summary>
    [JsonIgnore]
    public bool CanBeDynamic => Shape is EqShape.Bell or EqShape.LowShelf or EqShape.HighShelf;
    [JsonIgnore]
    public bool IsDynamic => CanBeDynamic && RangeDb != 0;
}

public sealed class EqShapeConverter : JsonConverter<EqShape>
{
    public override EqShape Read(ref System.Text.Json.Utf8JsonReader reader, Type type, System.Text.Json.JsonSerializerOptions options) =>
        Enum.TryParse<EqShape>(reader.GetString(), true, out var value) && Enum.IsDefined(value)
            ? value : throw new System.Text.Json.JsonException("Unknown EQ band shape.");

    public override void Write(System.Text.Json.Utf8JsonWriter writer, EqShape value, System.Text.Json.JsonSerializerOptions options) =>
        writer.WriteStringValue(value switch
        {
            EqShape.Bell => "bell", EqShape.LowShelf => "lowShelf", EqShape.HighShelf => "highShelf",
            EqShape.LowCut => "lowCut", EqShape.HighCut => "highCut", EqShape.Notch => "notch",
            EqShape.BandPass => "bandPass", EqShape.TiltShelf => "tiltShelf",
            _ => throw new System.Text.Json.JsonException("Unknown EQ band shape.")
        });
}

public sealed record ChainConfig(bool Bypassed, IReadOnlyList<EffectConfig> Effects);
/// <summary>
/// The saved presets. <paramref name="Modified"/> (engines with "presets.manage.v1") says when each
/// was last written, in milliseconds since 1970; older engines leave it out.
/// </summary>
public sealed record PresetList(IReadOnlyList<string> Names, IReadOnlyDictionary<string, long>? Modified = null);
public sealed record PresetName(string Name);
public sealed record PresetDocument(string Json);
internal sealed record MeterDescriptor(string Name, int Version, int ByteLength);

internal sealed record ErrorBody(string Code, string Message);

[JsonSourceGenerationOptions(
    PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase,
    UseStringEnumConverter = true)]
[JsonSerializable(typeof(EngineInfo))]
[JsonSerializable(typeof(DeviceList))]
[JsonSerializable(typeof(ErrorBody))]
[JsonSerializable(typeof(AudioState))]
[JsonSerializable(typeof(HeadphoneConfiguration))]
[JsonSerializable(typeof(PluginStatus))]
[JsonSerializable(typeof(AudioMeters))]
[JsonSerializable(typeof(AudioConfiguration))]
[JsonSerializable(typeof(ChainConfig))]
[JsonSerializable(typeof(PresetList))]
[JsonSerializable(typeof(PresetName))]
[JsonSerializable(typeof(PresetDocument))]
[JsonSerializable(typeof(MeterDescriptor))]
[JsonSerializable(typeof(System.Text.Json.JsonElement))]
[JsonSerializable(typeof(PluginParameterList))]
[JsonSerializable(typeof(PluginCompatibilityList))]
[JsonSerializable(typeof(DiagnosticsReport))]
[JsonSerializable(typeof(AsioDrivers))]
[JsonSerializable(typeof(SoundboardState))]
[JsonSerializable(typeof(SoundPlayRequest))]
[JsonSerializable(typeof(SoundStopRequest))]
[JsonSerializable(typeof(SoundVolumeRequest))]
[JsonSerializable(typeof(AppAudioList))]
[JsonSerializable(typeof(AppAudioRequest))]
[JsonSerializable(typeof(AppOutputPatch))]
[JsonSerializable(typeof(ChannelList))]
[JsonSerializable(typeof(ChannelLevels))]
[JsonSerializable(typeof(ChannelPatch))]
[JsonSerializable(typeof(ChannelGroupRequest))]
[JsonSerializable(typeof(MixPatch))]
[JsonSerializable(typeof(AsioPanel))]
[JsonSerializable(typeof(CableHearing))]
[JsonSerializable(typeof(DelayBreakdown))]
[JsonSerializable(typeof(LevelReading))]
[JsonSerializable(typeof(LevelCheckRequest))]
[JsonSerializable(typeof(SoundCheckState))]
[JsonSerializable(typeof(SoundCheckStart))]
[JsonSerializable(typeof(PluginParametersChanged))]
[JsonSerializable(typeof(PluginEditorChanged))]
[JsonSerializable(typeof(PluginEditorSize))]
[JsonSerializable(typeof(PluginEditorResized))]
[JsonSerializable(typeof(PluginEmbed))]
[JsonSerializable(typeof(PluginPlacement))]
[JsonSerializable(typeof(PluginInstance))]
[JsonSerializable(typeof(PluginEditorClose))]
[JsonSerializable(typeof(PluginEditorFit))]
[JsonSerializable(typeof(PluginParameterEdit))]
[JsonSerializable(typeof(PluginParameterText))]
internal sealed partial class EngineJsonContext : JsonSerializerContext;


public sealed class EffectKindConverter : JsonConverter<EffectKind>
{
    public override EffectKind Read(ref System.Text.Json.Utf8JsonReader reader, Type type, System.Text.Json.JsonSerializerOptions options) =>
        Enum.TryParse<EffectKind>(reader.GetString(), true, out var value) && Enum.IsDefined(value)
            ? value : throw new System.Text.Json.JsonException("Unknown effect type.");

    public override void Write(System.Text.Json.Utf8JsonWriter writer, EffectKind value, System.Text.Json.JsonSerializerOptions options) =>
        writer.WriteStringValue(value switch
        {
            EffectKind.Gain => "gain", EffectKind.HighPass => "highPass", EffectKind.Equalizer => "equalizer",
            EffectKind.Gate => "gate", EffectKind.Compressor => "compressor", EffectKind.Limiter => "limiter",
            EffectKind.Plugin => "plugin", EffectKind.NoiseSuppression => "noiseSuppression",
            _ => throw new System.Text.Json.JsonException("Unknown effect type.")
        });
}
