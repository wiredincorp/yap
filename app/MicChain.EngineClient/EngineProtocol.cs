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

public sealed record AudioSettings(bool Enabled, string? CaptureDeviceId, string? RenderDeviceId,
    int? CaptureChannel, float GainDb, bool Muted, bool LowLatency, ChainConfig? Chain = null, bool MonitorEnabled = false, string? MonitorDeviceId = null);

/// <summary>A complete configuration. Null device IDs follow the Windows defaults.</summary>
public sealed record AudioConfiguration(string? CaptureDeviceId, string? RenderDeviceId,
    int? CaptureChannel, float GainDb, bool Muted, bool LowLatency, bool MonitorEnabled = false, string? MonitorDeviceId = null);

public sealed record StreamInfo(string DeviceId, string DeviceName, int SampleRate, int Channels,
    int PeriodFrames, int BufferFrames, float StreamLatencyMs, bool NativeFormat);

public sealed record PassthroughInfo(StreamInfo Capture, StreamInfo Render, int SampleRate, int TargetBufferFrames);

public sealed record AudioState(AudioStatus Status, string? Error, AudioSettings Settings, PassthroughInfo? Streams, string? MonitorError = null,
    IReadOnlyList<PluginStatus>? Plugins = null, string? PluginsSuspended = null, uint PluginLatencySamples = 0);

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

/// <summary>One parameter of a hosted plugin. Values are normalized, 0 to 1.</summary>
public sealed record PluginParameter(uint Id, string Title, string Units, int StepCount, double DefaultValue,
    double Value, string Text, bool ReadOnly, bool Hidden, bool Bypass, bool CanAutomate);

public sealed record PluginParameterList(IReadOnlyList<PluginParameter> Parameters);

/// <summary>Values a plugin's own editor changed; <see cref="Reset"/> means fetch the list again.</summary>
public sealed record PluginParameterValue(uint ParamId, double Value, string Text);
public sealed record PluginParametersChanged(string Id, IReadOnlyList<PluginParameterValue>? Values = null, bool Reset = false);
public sealed record PluginEditorChanged(string Id, bool Open, bool Embedded = false);

/// <summary>An embedded plugin editor's size in physical pixels.</summary>
public sealed record PluginEditorSize(int Width, int Height, bool Resizable = false);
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
public enum EffectKind { Gain, HighPass, Equalizer, Gate, Compressor, Limiter, Plugin }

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
    /// <summary>
    /// Equalizer bands; empty is flat. Null means the single bell described by
    /// <see cref="FrequencyHz"/>, <see cref="GainDb"/> and <see cref="Q"/> (older presets).
    /// </summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<EqBand>? Bands { get; init; }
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
        && (Bands is null ? other.Bands is null : other.Bands is not null && Bands.SequenceEqual(other.Bands));

    public override int GetHashCode() =>
        HashCode.Combine(Kind, Enabled, GainDb, FrequencyHz, Q, ThresholdDb, Ratio,
            HashCode.Combine(AttackMs, ReleaseMs, CeilingDb, Plugin, Bands?.Count));

    /// <summary>The bands an equalizer runs, with older single-bell settings expressed as one band.</summary>
    public IReadOnlyList<EqBand> EffectiveBands() =>
        Bands ?? [new EqBand { Shape = EqShape.Bell, FrequencyHz = FrequencyHz, GainDb = GainDb, Q = Q }];
}

/// <summary>Band limits. MaxBands must match <c>MAX_EQ_BANDS</c> in chain.rs; the engine accepts ±30 dB, the editor offers ±24.</summary>
public static class EqLimits
{
    public const int MaxBands = 8;
    public const float MaxGainDb = 24;
    public const float MinQ = 0.1f, MaxQ = 40;
}

[JsonConverter(typeof(EqShapeConverter))]
public enum EqShape { Bell, LowShelf, HighShelf, LowCut, HighCut, Notch }

public sealed record EqBand
{
    public EqShape Shape { get; init; }
    public bool Enabled { get; init; } = true;
    public float FrequencyHz { get; init; } = 1000;
    public float GainDb { get; init; }
    public float Q { get; init; } = 1;
    /// <summary>Cut and notch filters have no gain parameter.</summary>
    [JsonIgnore]
    public bool HasGain => Shape is EqShape.Bell or EqShape.LowShelf or EqShape.HighShelf;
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
            _ => throw new System.Text.Json.JsonException("Unknown EQ band shape.")
        });
}

public sealed record ChainConfig(bool Bypassed, IReadOnlyList<EffectConfig> Effects);
public sealed record PresetList(IReadOnlyList<string> Names);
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
            EffectKind.Plugin => "plugin",
            _ => throw new System.Text.Json.JsonException("Unknown effect type.")
        });
}
