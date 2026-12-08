using System.IO.MemoryMappedFiles;
using System.Runtime.CompilerServices;
using System.Runtime.Versioning;

namespace MicChain.EngineClient;

/// <summary>
/// Live spectra and stage meters for the effect editors. Reuse one instance:
/// <see cref="EngineConnection.TryReadAnalysis"/> fills it in place, so a
/// 30 Hz display loop allocates nothing.
/// </summary>
public sealed class AnalysisSnapshot
{
    /// <summary>Display points of each spectrum; must match <c>SPECTRUM_BINS</c> in analysis.rs.</summary>
    public const int Bins = 256;
    public const int Stages = 16;
    public const int Bands = 8;
    public const double LowestHz = 20, HighestHz = 20_000;
    public const float FloorDb = -120;

    private static readonly double[] BinFrequencies = BuildBinFrequencies();

    private static double[] BuildBinFrequencies()
    {
        var table = new double[Bins];
        var ratio = HighestHz / LowestHz;
        for (var i = 0; i < Bins; i++)
        {
            table[i] = LowestHz * Math.Pow(ratio, i / (double)(Bins - 1));
        }
        return table;
    }

    /// <summary>Centre frequency of display point <paramref name="index"/>.</summary>
    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    public static double BinFrequency(int index) =>
        (uint)index < Bins
            ? BinFrequencies[index]
            : LowestHz * Math.Pow(HighestHz / LowestHz, index / (double)(Bins - 1));

    /// <summary>False while audio is stopped; the other values are then stale.</summary>
    public bool Live { get; internal set; }
    public uint SampleRate { get; internal set; }
    public ulong Sequence { get; internal set; }
    /// <summary>Spectrum entering the chain, dB with a 4.5 dB/octave tilt around 1 kHz.</summary>
    public float[] Input { get; } = new float[Bins];
    /// <summary>Spectrum leaving the chain.</summary>
    public float[] Output { get; } = new float[Bins];
    /// <summary>Highest input sample of each stage since the last reading, dBFS.</summary>
    public float[] StageInputDb { get; } = new float[Stages];
    /// <summary>Deepest gain reduction of each stage since the last reading, dB (0 or negative).</summary>
    public float[] StageReductionDb { get; } = new float[Stages];
    /// <summary>Gain change of each dynamic EQ band, dB, at <c>stage * Bands + band</c>.</summary>
    public float[] BandDeltaDb { get; } = new float[Stages * Bands];
}

/// <summary>Read-only view of the engine's analysis mapping (see meters.rs, AnalysisBlock).</summary>
[SupportedOSPlatform("windows")]
internal sealed class AnalysisReader : IDisposable
{
    private const int Values = 2 * AnalysisSnapshot.Bins + 2 * AnalysisSnapshot.Stages + AnalysisSnapshot.Stages * AnalysisSnapshot.Bands;
    private const int Bytes = 40 + 4 * Values;
    private readonly MemoryMappedFile _mapping;
    private readonly MemoryMappedViewAccessor _view;

    public AnalysisReader(MeterDescriptor descriptor)
    {
        if (descriptor.Version != 1 || descriptor.ByteLength != Bytes)
        {
            throw new EngineException("analysis_version", "Unsupported shared analysis layout.");
        }
        _mapping = MemoryMappedFile.OpenExisting(descriptor.Name, MemoryMappedFileRights.Read);
        try
        {
            _view = _mapping.CreateViewAccessor(0, Bytes, MemoryMappedFileAccess.Read);
            if (_view.ReadUInt32(0) != 0x4d434132 || _view.ReadUInt32(4) != 1
                || _view.ReadUInt32(20) != AnalysisSnapshot.Bins || _view.ReadUInt32(24) != AnalysisSnapshot.Stages
                || _view.ReadUInt32(28) != AnalysisSnapshot.Bands)
            {
                _view.Dispose();
                throw new EngineException("analysis_version", "Invalid shared analysis header.");
            }
        }
        catch { _mapping.Dispose(); throw; }
    }

    public bool Read(AnalysisSnapshot into)
    {
        const int bins = AnalysisSnapshot.Bins;
        const int stages = AnalysisSnapshot.Stages;
        for (var attempt = 0; attempt < 4; attempt++)
        {
            var before = _view.ReadUInt64(8);
            if ((before & 1) != 0) { continue; }
            Thread.MemoryBarrier();
            var rate = _view.ReadUInt32(16);
            var live = (_view.ReadUInt32(32) & 1) != 0;
            // Read directly into destination arrays (single copy, no intermediate float[] buffer).
            _view.ReadArray(40, into.Input, 0, bins);
            _view.ReadArray(40 + 4 * bins, into.Output, 0, bins);
            _view.ReadArray(40 + 4 * (2 * bins), into.StageInputDb, 0, stages);
            _view.ReadArray(40 + 4 * (2 * bins + stages), into.StageReductionDb, 0, stages);
            _view.ReadArray(40 + 4 * (2 * bins + 2 * stages), into.BandDeltaDb, 0, into.BandDeltaDb.Length);
            Thread.MemoryBarrier();
            if (before != _view.ReadUInt64(8)) { continue; }
            into.Live = live;
            into.SampleRate = rate;
            into.Sequence = before;
            return true;
        }
        return false;
    }

    public void Dispose() { _view.Dispose(); _mapping.Dispose(); }
}
