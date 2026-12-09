using System.Runtime.InteropServices;

namespace MicChain.App;

/// <summary>
/// The Windows endpoint settings that cable setup reads and repairs: whether an
/// endpoint is turned on, its device format and its level.
///
/// Reading uses the documented MMDevice API. Turning an endpoint on and
/// changing its format have no documented API; they go through IPolicyConfig,
/// the interface the Windows Sound control panel itself uses. Those calls
/// happen only when the user presses a button, and a failure is reported so
/// the user can make the same change in Windows sound settings.
///
/// The engine owns audio streams; nothing here opens one.
/// </summary>
internal static class WindowsAudioEndpoints
{
    private const uint Active = 1, Disabled = 2;
    private const int ClsctxAll = 23, Render = 0, Capture = 1, ExclusiveMode = 1;
    private const ushort VtLpwstr = 31, VtBlob = 65, WaveFormatExtensible = 0xFFFE;
    private static readonly PropertyKey FriendlyName = new(new("a45c254e-df1c-4efd-8020-67d146a850e0"), 14);
    private static readonly PropertyKey DeviceFormat = new(new("f19f064d-082c-4e27-bc73-6882a1bb8e4c"), 0);
    private static readonly Guid PcmSubtype = new("00000001-0000-0010-8000-00aa00389b71");
    private static readonly Guid FloatSubtype = new("00000003-0000-0010-8000-00aa00389b71");

    /// <summary>Every endpoint of an installed virtual cable, including ones turned off in Windows.</summary>
    public static IReadOnlyList<CableEndpoint> SnapshotCables()
    {
        var found = new List<CableEndpoint>();
        try
        {
            var enumerator = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom();
            foreach (var flow in new[] { Render, Capture })
            {
                if (enumerator.EnumAudioEndpoints(flow, Active | Disabled, out var collection) != 0) { continue; }
                collection.GetCount(out var count);
                for (uint index = 0; index < count; index++)
                {
                    // An endpoint can vanish while it is being read; skip it.
                    if (collection.Item(index, out var device) != 0) { continue; }
                    try { if (Read(device, flow == Render) is { } endpoint) { found.Add(endpoint); } }
                    catch (Exception error) when (IsComFailure(error)) { }
                }
            }
        }
        catch (Exception error) when (IsComFailure(error)) { }
        return found;
    }

    /// <summary>Turns on an endpoint that was disabled in Windows sound settings.</summary>
    public static string? Enable(CableEndpoint endpoint) => Run($"turn on {endpoint.Name}", () =>
        ((IPolicyConfig)new PolicyConfigClient()).SetEndpointVisibility(endpoint.Id, 1));

    /// <summary>
    /// Windows' default playback and recording devices for each role (console,
    /// multimedia, communications). Turning an endpoint on can make Windows pick
    /// it as a default, often one it held before it was turned off; a cable
    /// suddenly being the default speaker or microphone would surprise the user.
    /// </summary>
    public static IReadOnlyDictionary<(int Flow, int Role), string> Defaults()
    {
        var found = new Dictionary<(int Flow, int Role), string>();
        try
        {
            var enumerator = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom();
            foreach (var flow in new[] { Render, Capture })
            {
                for (var role = 0; role < 3; role++)
                {
                    // No default for this flow (no device at all) reads as a failure; leave it out.
                    if (enumerator.GetDefaultAudioEndpoint(flow, role, out var device) == 0 && device.GetId(out var id) == 0) { found[(flow, role)] = id; }
                }
            }
        }
        catch (Exception error) when (IsComFailure(error)) { }
        return found;
    }

    /// <summary>Restores defaults Windows moved to either side of the cable during activation.</summary>
    public static string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable) =>
        CableRouting.JoinProblems(CableRouting.DefaultsToRestore(before, Defaults(), cable).Select(restore =>
            Run($"keep your default {(restore.Flow == Render ? "playback" : "recording")} device",
                () => ((IPolicyConfig)new PolicyConfigClient()).SetDefaultEndpoint(restore.Id, restore.Role))));

    /// <summary>
    /// Moves every Windows default playback role that plays to <paramref name="from"/>
    /// to <paramref name="to"/>: the Headphones card's fix for Windows playing
    /// into a cable nobody hears. The user can move it back in Sound settings.
    /// </summary>
    public static string? MovePlayback(string from, string to, string name)
    {
        var defaults = Defaults();
        return CableRouting.JoinProblems(Enumerable.Range(0, 3)
            .Where(role => defaults.TryGetValue((Render, role), out var id) && string.Equals(id, from, StringComparison.OrdinalIgnoreCase))
            .Select(role => Run($"play Windows sound on {name}", () => ((IPolicyConfig)new PolicyConfigClient()).SetDefaultEndpoint(to, role))));
    }

    /// <summary>Sets the level at which sound passes through unchanged, and unmutes.</summary>
    public static string? ResetLevel(CableEndpoint endpoint) => Run($"reset the level of {endpoint.Name}", () =>
    {
        var volume = Activate<IAudioEndpointVolume>(Device(endpoint.Id));
        var context = Guid.Empty;
        var result = volume.SetMasterVolumeLevel(endpoint.NormalLevelDb, ref context);
        return result < 0 ? result : volume.SetMute(0, ref context);
    });

    /// <summary>
    /// Gives both sides of a cable the same device format. The recording side
    /// takes the playback side's format when it can; otherwise both move to
    /// 48 kHz 16-bit stereo. Returns null on success, else what went wrong.
    /// </summary>
    public static string? MatchFormats(Cable cable) => Run($"match the formats of {cable.Name}", () =>
    {
        var policy = (IPolicyConfig)new PolicyConfigClient();
        if (ReadFormat(Device(cable.Playback.Id)) is { } source && Supports(cable.Recording.Id, source))
        {
            return SetFormat(policy, cable.Recording.Id, source);
        }
        var common = BuildFormat(48_000, 2, 16, PcmSubtype, 0x3);
        if (!Supports(cable.Playback.Id, common) || !Supports(cable.Recording.Id, common)) { return unchecked((int)0x88890008); }
        var result = SetFormat(policy, cable.Playback.Id, common);
        return result < 0 ? result : SetFormat(policy, cable.Recording.Id, common);
    });

    private static CableEndpoint? Read(IMMDevice device, bool playback)
    {
        if (device.GetId(out var id) != 0 || device.GetState(out var state) != 0) { return null; }
        if (device.OpenPropertyStore(0, out var store) != 0) { return null; }
        var name = ReadString(store, FriendlyName);
        if (name is null || !CableSetup.IsCableDevice(CableSetup.SplitName(name).Device, out _)) { return null; }

        var format = ReadFormat(store);
        var (rate, channels) = format is null ? (0, 0) : (BitConverter.ToInt32(format, 4), BitConverter.ToUInt16(format, 2));
        var enabled = state == Active;
        float? level = null; float min = 0, max = 0; var muted = false;
        if (enabled)
        {
            try
            {
                var volume = Activate<IAudioEndpointVolume>(device);
                if (volume.GetMasterVolumeLevel(out var db) == 0 && volume.GetVolumeRange(out min, out max, out _) == 0)
                {
                    level = db;
                    muted = volume.GetMute(out var mute) == 0 && mute != 0;
                }
            }
            catch (Exception error) when (IsComFailure(error)) { }
        }
        return new CableEndpoint(id, name, playback, enabled, rate, channels, level, min, max, muted);
    }

    private static IMMDevice Device(string id)
    {
        var enumerator = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom();
        Marshal.ThrowExceptionForHR(enumerator.GetDevice(id, out var device));
        return device;
    }

    private static T Activate<T>(IMMDevice device) where T : class
    {
        var iid = typeof(T).GUID;
        Marshal.ThrowExceptionForHR(device.Activate(ref iid, ClsctxAll, IntPtr.Zero, out var instance));
        return (T)instance;
    }

    private static byte[]? ReadFormat(IMMDevice device) =>
        device.OpenPropertyStore(0, out var store) == 0 ? ReadFormat(store) : null;

    /// <summary>The endpoint's device format as raw WAVEFORMATEX bytes.</summary>
    private static byte[]? ReadFormat(IPropertyStore store)
    {
        var key = DeviceFormat;
        if (store.GetValue(ref key, out var value) != 0) { return null; }
        try
        {
            // PROPVARIANT blob: byte count in the first union field, pointer in the second.
            var length = (int)(value.First.ToInt64() & 0xFFFF_FFFF);
            if (value.Type != VtBlob || length < 18 || value.Second == IntPtr.Zero) { return null; }
            var bytes = new byte[length];
            Marshal.Copy(value.Second, bytes, 0, length);
            return bytes;
        }
        finally { _ = PropVariantClear(ref value); }
    }

    private static string? ReadString(IPropertyStore store, PropertyKey key)
    {
        if (store.GetValue(ref key, out var value) != 0) { return null; }
        try { return value.Type == VtLpwstr ? Marshal.PtrToStringUni(value.First) : null; }
        finally { _ = PropVariantClear(ref value); }
    }

    /// <summary>Whether the endpoint's driver accepts this format (the same test the Sound control panel lists formats by).</summary>
    private static bool Supports(string id, byte[] format)
    {
        var client = Activate<IAudioClient>(Device(id));
        var pinned = GCHandle.Alloc(format, GCHandleType.Pinned);
        try { return client.IsFormatSupported(ExclusiveMode, pinned.AddrOfPinnedObject(), IntPtr.Zero) == 0; }
        finally { pinned.Free(); }
    }

    private static int SetFormat(IPolicyConfig policy, string id, byte[] format)
    {
        var channels = BitConverter.ToUInt16(format, 2);
        var extensible = BitConverter.ToUInt16(format, 0) == WaveFormatExtensible && format.Length >= 40;
        var mask = extensible ? BitConverter.ToUInt32(format, 20) : channels switch { 1 => 0x4u, 2 => 0x3u, _ => 0u };
        // Windows mixes shared streams in 32-bit float at the device's rate and layout.
        var mix = BuildFormat(BitConverter.ToInt32(format, 4), channels, 32, FloatSubtype, mask);
        var device = GCHandle.Alloc(format, GCHandleType.Pinned);
        var shared = GCHandle.Alloc(mix, GCHandleType.Pinned);
        try { return policy.SetDeviceFormat(id, device.AddrOfPinnedObject(), shared.AddrOfPinnedObject()); }
        finally { device.Free(); shared.Free(); }
    }

    /// <summary>A WAVEFORMATEXTENSIBLE as bytes.</summary>
    private static byte[] BuildFormat(int rate, ushort channels, ushort bits, Guid subtype, uint mask)
    {
        var bytes = new byte[40];
        var align = (ushort)(channels * bits / 8);
        BitConverter.TryWriteBytes(bytes.AsSpan(0), WaveFormatExtensible);
        BitConverter.TryWriteBytes(bytes.AsSpan(2), channels);
        BitConverter.TryWriteBytes(bytes.AsSpan(4), rate);
        BitConverter.TryWriteBytes(bytes.AsSpan(8), rate * align);
        BitConverter.TryWriteBytes(bytes.AsSpan(12), align);
        BitConverter.TryWriteBytes(bytes.AsSpan(14), bits);
        BitConverter.TryWriteBytes(bytes.AsSpan(16), (ushort)22);
        BitConverter.TryWriteBytes(bytes.AsSpan(18), bits);
        BitConverter.TryWriteBytes(bytes.AsSpan(20), mask);
        subtype.TryWriteBytes(bytes.AsSpan(24));
        return bytes;
    }

    /// <summary>Runs a call that returns an HRESULT; null on success, else a sentence for the user.</summary>
    private static string? Run(string what, Func<int> call)
    {
        try
        {
            // Negative is failure. S_FALSE (1) is success: "already at that value".
            var result = call();
            return result >= 0 ? null : $"Windows would not {what} (error 0x{result:X8}).";
        }
        catch (Exception error) when (IsComFailure(error)) { return $"Windows would not {what}: {error.Message}"; }
    }

    private static bool IsComFailure(Exception error) =>
        error is COMException or InvalidCastException or UnauthorizedAccessException or ArgumentException
            or InvalidComObjectException or NotSupportedException or FileNotFoundException;

    [DllImport("ole32.dll")]
    private static extern int PropVariantClear(ref PropVariant value);

    [StructLayout(LayoutKind.Sequential)]
    private struct PropertyKey(Guid format, uint id)
    {
        public Guid Format = format;
        public uint Id = id;
    }

    /// <summary>PROPVARIANT on x64: the type, three reserved words, then a 16-byte union.</summary>
    [StructLayout(LayoutKind.Sequential)]
    private struct PropVariant
    {
        public ushort Type;
        public ushort Reserved1, Reserved2, Reserved3;
        public IntPtr First, Second;
    }

    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    private class MMDeviceEnumeratorCom;

    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDeviceEnumerator
    {
        [PreserveSig] int EnumAudioEndpoints(int flow, uint stateMask, out IMMDeviceCollection devices);
        [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IMMDevice device);
        [PreserveSig] int GetDevice([MarshalAs(UnmanagedType.LPWStr)] string id, out IMMDevice device);
    }

    [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDeviceCollection
    {
        [PreserveSig] int GetCount(out uint count);
        [PreserveSig] int Item(uint index, out IMMDevice device);
    }

    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDevice
    {
        [PreserveSig] int Activate(ref Guid iid, int context, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object instance);
        [PreserveSig] int OpenPropertyStore(uint access, out IPropertyStore store);
        [PreserveSig] int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
        [PreserveSig] int GetState(out uint state);
    }

    [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPropertyStore
    {
        [PreserveSig] int GetCount(out uint count);
        [PreserveSig] int GetAt(uint index, out PropertyKey key);
        [PreserveSig] int GetValue(ref PropertyKey key, out PropVariant value);
    }

    // Method order is the vtable order; unused leading methods are placeholders.
    [ComImport, Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioEndpointVolume
    {
        [PreserveSig] int RegisterControlChangeNotify(IntPtr notify);
        [PreserveSig] int UnregisterControlChangeNotify(IntPtr notify);
        [PreserveSig] int GetChannelCount(out uint count);
        [PreserveSig] int SetMasterVolumeLevel(float levelDb, ref Guid context);
        [PreserveSig] int SetMasterVolumeLevelScalar(float level, ref Guid context);
        [PreserveSig] int GetMasterVolumeLevel(out float levelDb);
        [PreserveSig] int GetMasterVolumeLevelScalar(out float level);
        [PreserveSig] int SetChannelVolumeLevel(uint channel, float levelDb, ref Guid context);
        [PreserveSig] int SetChannelVolumeLevelScalar(uint channel, float level, ref Guid context);
        [PreserveSig] int GetChannelVolumeLevel(uint channel, out float levelDb);
        [PreserveSig] int GetChannelVolumeLevelScalar(uint channel, out float level);
        [PreserveSig] int SetMute(int mute, ref Guid context);
        [PreserveSig] int GetMute(out int mute);
        [PreserveSig] int GetVolumeStepInfo(out uint step, out uint stepCount);
        [PreserveSig] int VolumeStepUp(ref Guid context);
        [PreserveSig] int VolumeStepDown(ref Guid context);
        [PreserveSig] int QueryHardwareSupport(out uint mask);
        [PreserveSig] int GetVolumeRange(out float minDb, out float maxDb, out float incrementDb);
    }

    [ComImport, Guid("1CB9AD4C-DBFA-4C32-B178-C2F568A703B2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioClient
    {
        [PreserveSig] int Initialize(int mode, int flags, long bufferDuration, long periodicity, IntPtr format, IntPtr session);
        [PreserveSig] int GetBufferSize(out uint frames);
        [PreserveSig] int GetStreamLatency(out long latency);
        [PreserveSig] int GetCurrentPadding(out uint frames);
        [PreserveSig] int IsFormatSupported(int mode, IntPtr format, IntPtr closestMatch);
    }

    [ComImport, Guid("870AF99C-171D-4F9E-AF0D-E63DF40C2BC9")]
    private class PolicyConfigClient;

    [ComImport, Guid("F8679F50-850A-41CF-9C72-430F290290C8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPolicyConfig
    {
        [PreserveSig] int GetMixFormat([MarshalAs(UnmanagedType.LPWStr)] string id, out IntPtr format);
        [PreserveSig] int GetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, int useDefault, out IntPtr format);
        [PreserveSig] int ResetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id);
        [PreserveSig] int SetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr deviceFormat, IntPtr mixFormat);
        [PreserveSig] int GetProcessingPeriod();
        [PreserveSig] int SetProcessingPeriod();
        [PreserveSig] int GetShareMode();
        [PreserveSig] int SetShareMode();
        [PreserveSig] int GetPropertyValue();
        [PreserveSig] int SetPropertyValue();
        [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, int role);
        [PreserveSig] int SetEndpointVisibility([MarshalAs(UnmanagedType.LPWStr)] string id, int visible);
    }
}


internal sealed class LiveCableEndpoints : ICableEndpoints
{
    public IReadOnlyList<CableEndpoint> Snapshot() => WindowsAudioEndpoints.SnapshotCables();
    public IReadOnlyDictionary<(int Flow, int Role), string> Defaults() => WindowsAudioEndpoints.Defaults();
    public string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable) =>
        WindowsAudioEndpoints.RestoreDefaults(before, cable);
    public string? Enable(CableEndpoint endpoint) => WindowsAudioEndpoints.Enable(endpoint);
    public string? MatchFormats(Cable cable) => WindowsAudioEndpoints.MatchFormats(cable);
    public string? ResetLevel(CableEndpoint endpoint) => WindowsAudioEndpoints.ResetLevel(endpoint);
}

internal sealed class SimulatedCableEndpoints(string file) : ICableEndpoints
{
    private const string Simulated = "This test session uses stand-in cable endpoints and does not change Windows sound settings.";

    public IReadOnlyList<CableEndpoint> Snapshot()
    {
        try { return CableSetup.ParseEndpoints(File.ReadAllText(file)); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Text.Json.JsonException) { return []; }
    }

    public IReadOnlyDictionary<(int Flow, int Role), string> Defaults() => new Dictionary<(int, int), string>();
    public string? RestoreDefaults(IReadOnlyDictionary<(int Flow, int Role), string> before, Cable cable) => null;
    public string? Enable(CableEndpoint endpoint) => Simulated;
    public string? MatchFormats(Cable cable) => Simulated;
    public string? ResetLevel(CableEndpoint endpoint) => Simulated;
}
