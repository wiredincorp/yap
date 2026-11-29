using System.IO.MemoryMappedFiles;
using System.Runtime.Versioning;

namespace MicChain.EngineClient;

/// <summary>Read-only, versioned x64 meter mapping. Sequence guards prevent torn snapshots.</summary>
[SupportedOSPlatform("windows")]
internal sealed class MeterReader : IDisposable
{
    private readonly MemoryMappedFile _mapping;
    private readonly MemoryMappedViewAccessor _view;

    public MeterReader(MeterDescriptor descriptor)
    {
        if (descriptor.Version != 1 || descriptor.ByteLength != 112)
        {
            throw new EngineException("meter_version", "Unsupported shared meter layout.");
        }
        _mapping = MemoryMappedFile.OpenExisting(descriptor.Name, MemoryMappedFileRights.Read);
        try
        {
            _view = _mapping.CreateViewAccessor(0, descriptor.ByteLength, MemoryMappedFileAccess.Read);
            if (_view.ReadUInt32(0) != 0x4d434d32 || _view.ReadUInt32(4) != 1)
            {
                _view.Dispose();
                throw new EngineException("meter_version", "Invalid shared meter header.");
            }
        }
        catch { _mapping.Dispose(); throw; }
    }

    public AudioMeters? Read()
    {
        // Retry a bounded number of times; a busy writer can simply be sampled
        // again at the next display tick. Every payload slot is aligned to 8.
        for (var attempt = 0; attempt < 4; attempt++)
        {
            var before = _view.ReadUInt64(8);
            if ((before & 1) != 0) { continue; }
            Thread.MemoryBarrier();
            var value = new AudioMeters(
                _view.ReadUInt64(16), _view.ReadUInt64(24), _view.ReadUInt64(32),
                _view.ReadUInt64(40), _view.ReadUInt64(48), _view.ReadUInt64(56),
                (uint)_view.ReadUInt64(64), Float(72), Float(80), Float(88),
                _view.ReadUInt64(96), _view.ReadUInt64(104) != 0, before);
            Thread.MemoryBarrier();
            if (before == _view.ReadUInt64(8)) { return value; }
        }
        return null;
    }

    private float Float(long offset) => BitConverter.UInt32BitsToSingle((uint)_view.ReadUInt64(offset));
    public void Dispose() { _view.Dispose(); _mapping.Dispose(); }
}
