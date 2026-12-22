using System.Collections.Concurrent;
using System.Diagnostics;
using System.Runtime.InteropServices;

namespace MicChain.App;

internal sealed record WindowsSession(
    string Id,
    string Device,
    string? DeviceName,
    string? Path,
    string Name,
    uint ProcessId,
    bool IsSystemSounds,
    bool Active,
    float Volume,
    bool Muted,
    float Peak)
{
    public string? Exe => System.IO.Path.GetFileName(Path);
}

/// <summary>
/// Live Windows playback sessions for the Mixer page. The MTA worker thread owns all Core Audio
/// COM references. Volume and mute edits apply directly to the live session COM controls in the
/// targeted group, never touching the mic engine or routing audio into the microphone.
/// </summary>
internal sealed class WindowsAudioSessions : IDisposable
{
    private const uint ClsctxAll = 23;
    private const uint DeviceStateActive = 1;
    private const int DataFlowRender = 0;
    private const int RoleMultimedia = 1;
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private const ushort VtLpwstr = 31;
    private static readonly PropertyKey FriendlyNameKey = new(new("a45c254e-df1c-4efd-8020-67d146a850e0"), 14);

    private sealed record Edit(string Id, float? Volume, bool? Mute, int Revision);

    private sealed class SessionInstance
    {
        public required string InstanceId;
        public required string GroupId;
        public required string DeviceId;
        public string? DeviceName;
        public string? Path;
        public required string Name;
        public uint ProcessId;
        public bool IsSystemSounds;
        public required ISession Control;
    }

    private readonly BlockingCollection<Edit> _edits = new();
    private readonly Dictionary<string, SessionInstance> _instances = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string> _friendlyNames = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string?> _deviceNames = new(StringComparer.OrdinalIgnoreCase);
    private readonly Action<WindowsSession[], int, string?> _publish;
    private readonly uint _selfPid = (uint)Environment.ProcessId;
    private int _revision;
    private volatile bool _disposed;

    public int Revision => Volatile.Read(ref _revision);

    public WindowsAudioSessions(Action<WindowsSession[], int, string?> publish)
    {
        _publish = publish;
        var worker = new Thread(Run) { IsBackground = true, Name = "Windows volume mixer" };
        worker.SetApartmentState(ApartmentState.MTA);
        worker.Start();
    }

    public void SetVolume(string id, double level)
    {
        if (_disposed) { return; }
        var rev = Interlocked.Increment(ref _revision);
        try { _edits.Add(new(id, (float)Math.Clamp(level, 0, 1), null, rev)); }
        catch (Exception e) when (e is InvalidOperationException or ObjectDisposedException) { }
    }

    public void SetMute(string id, bool muted)
    {
        if (_disposed) { return; }
        var rev = Interlocked.Increment(ref _revision);
        try { _edits.Add(new(id, null, muted, rev)); }
        catch (Exception e) when (e is InvalidOperationException or ObjectDisposedException) { }
    }

    public void Dispose()
    {
        _disposed = true;
        try { _edits.CompleteAdding(); }
        catch (ObjectDisposedException) { }
    }

    private static bool Unavailable(Exception error) =>
        error is COMException or InvalidCastException or UnauthorizedAccessException or InvalidComObjectException
            or ArgumentException or NotSupportedException;

    private void Run()
    {
        var revision = 0;
        long discoverAt = 0;
        try
        {
            while (!_edits.IsCompleted)
            {
                string? error = null;
                if (Environment.TickCount64 >= discoverAt)
                {
                    try { Discover(); }
                    catch (Exception e) when (Unavailable(e)) { error = "Windows audio sessions are unavailable."; }
                    discoverAt = Environment.TickCount64 + 750;
                }

                // Apply any queued edits immediately; coalesce bursts per strip so drags stay live.
                var pending = DrainEdits(ref revision);
                if (pending.Count > 0)
                {
                    ApplyEdits(pending, ref error);
                }

                var snapshot = SampleSnapshot();
                _publish(snapshot, revision, error);

                if (_edits.IsCompleted) { break; }

                // Wake immediately on the next user edit, or sample peaks every 80 ms.
                try
                {
                    if (_edits.TryTake(out var next, 80))
                    {
                        var immediate = new Dictionary<string, (float? Volume, bool? Mute)>(StringComparer.OrdinalIgnoreCase);
                        MergeEdit(immediate, next, ref revision);
                        while (_edits.TryTake(out var more)) { MergeEdit(immediate, more, ref revision); }
                        ApplyEdits(immediate, ref error);
                        _publish(SampleSnapshot(), revision, error);
                    }
                }
                catch (Exception e) when (e is InvalidOperationException or ObjectDisposedException) { break; }
            }
        }
        finally
        {
            foreach (var instance in _instances.Values) { SafeRelease(instance.Control); }
            _instances.Clear();
            _edits.Dispose();
        }
    }

    private Dictionary<string, (float? Volume, bool? Mute)> DrainEdits(ref int revision)
    {
        var pending = new Dictionary<string, (float? Volume, bool? Mute)>(StringComparer.OrdinalIgnoreCase);
        while (_edits.TryTake(out var edit)) { MergeEdit(pending, edit, ref revision); }
        return pending;
    }

    private static void MergeEdit(Dictionary<string, (float? Volume, bool? Mute)> pending, Edit edit, ref int revision)
    {
        if (edit.Revision > revision) { revision = edit.Revision; }
        pending.TryGetValue(edit.Id, out var current);
        pending[edit.Id] = (edit.Volume ?? current.Volume, edit.Mute ?? current.Mute);
    }

    private void ApplyEdits(Dictionary<string, (float? Volume, bool? Mute)> pending, ref string? error)
    {
        var context = Guid.Empty;
        foreach (var (groupId, change) in pending)
        {
            var matched = false;
            foreach (var instance in _instances.Values)
            {
                if (!string.Equals(instance.GroupId, groupId, StringComparison.OrdinalIgnoreCase)) { continue; }
                matched = true;
                try
                {
                    var volume = (ISimpleAudioVolume)instance.Control;
                    if (change.Volume is { } level) { volume.SetMasterVolume(level, ref context); }
                    if (change.Mute is { } muted) { volume.SetMute(muted, ref context); }
                }
                catch (Exception e) when (Unavailable(e)) { error = "Windows couldn't change this session."; }
            }
            if (!matched) { error = "This audio session ended."; }
        }
    }

    private WindowsSession[] SampleSnapshot()
    {
        var grouped = new Dictionary<string, (SessionInstance Rep, bool Active, float Volume, bool HasActiveVolume, bool AllMuted, bool AllActiveMuted, bool HasActive, float Peak)>(StringComparer.OrdinalIgnoreCase);
        foreach (var instance in _instances.Values)
        {
            try
            {
                instance.Control.GetState(out var state);
                if (state == 2) { continue; } // AudioSessionStateExpired
                var active = state == 1;      // AudioSessionStateActive
                var volume = (ISimpleAudioVolume)instance.Control;
                volume.GetMasterVolume(out var level);
                volume.GetMute(out var muted);
                float peak = 0;
                if (!muted && active && instance.Control is IMeter meter)
                {
                    _ = meter.GetPeakValue(out peak);
                    if (!float.IsFinite(peak) || peak < 0) { peak = 0; }
                }

                if (!grouped.TryGetValue(instance.GroupId, out var acc))
                {
                    grouped[instance.GroupId] = (instance, active, level, active, muted, active && muted, active, peak);
                }
                else
                {
                    var rep = !acc.HasActive && active ? instance : acc.Rep;
                    var chosenVolume = acc.HasActiveVolume ? acc.Volume : active ? level : acc.Volume;
                    var hasActive = acc.HasActive || active;
                    var allActiveMuted = acc.HasActive
                        ? (active ? acc.AllActiveMuted && muted : acc.AllActiveMuted)
                        : (active && muted);
                    grouped[instance.GroupId] = (
                        rep,
                        acc.Active || active,
                        chosenVolume,
                        acc.HasActiveVolume || active,
                        acc.AllMuted && muted,
                        allActiveMuted,
                        hasActive,
                        Math.Max(acc.Peak, peak));
                }
            }
            catch (Exception e) when (Unavailable(e)) { /* Session disconnected during this sample. */ }
        }

        var list = new List<WindowsSession>(grouped.Count);
        foreach (var (groupId, acc) in grouped)
        {
            var muted = acc.HasActive ? acc.AllActiveMuted : acc.AllMuted;
            list.Add(new WindowsSession(
                groupId,
                acc.Rep.DeviceId,
                acc.Rep.DeviceName,
                acc.Rep.Path,
                acc.Rep.Name,
                acc.Rep.ProcessId,
                acc.Rep.IsSystemSounds,
                acc.Active,
                acc.Volume,
                muted,
                muted ? 0 : acc.Peak));
        }

        list.Sort((a, b) =>
        {
            var sys = a.IsSystemSounds.CompareTo(b.IsSystemSounds);
            if (sys != 0) { return sys; }
            var name = StringComparer.CurrentCultureIgnoreCase.Compare(a.Name, b.Name);
            if (name != 0) { return name; }
            var dev = StringComparer.OrdinalIgnoreCase.Compare(a.DeviceName ?? a.Device, b.DeviceName ?? b.Device);
            return dev != 0 ? dev : StringComparer.OrdinalIgnoreCase.Compare(a.Id, b.Id);
        });
        return list.ToArray();
    }

    private void Discover()
    {
        var found = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var enumerator = (IDeviceEnumerator)new DeviceEnumerator();
        try
        {
            var defaultDeviceId = DefaultRenderDeviceId(enumerator);
            enumerator.EnumAudioEndpoints(DataFlowRender, DeviceStateActive, out var outputs);
            try
            {
                outputs.GetCount(out var count);
                for (uint i = 0; i < count; i++)
                {
                    try
                    {
                        outputs.Item(i, out var device);
                        try { ReadDevice(device, defaultDeviceId, found); }
                        finally { SafeRelease(device); }
                    }
                    catch (Exception e) when (Unavailable(e)) { /* One endpoint may be unplugged. */ }
                }
            }
            finally { SafeRelease(outputs); }
        }
        finally { SafeRelease(enumerator); }

        foreach (var id in _instances.Keys.Where(id => !found.Contains(id)).ToArray())
        {
            SafeRelease(_instances[id].Control);
            _instances.Remove(id);
        }
    }

    private static string? DefaultRenderDeviceId(IDeviceEnumerator enumerator)
    {
        try
        {
            if (enumerator.GetDefaultAudioEndpoint(DataFlowRender, RoleMultimedia, out var device) != 0 || device is null) { return null; }
            try { device.GetId(out var id); return id; }
            finally { SafeRelease(device); }
        }
        catch (Exception e) when (Unavailable(e)) { return null; }
    }

    private void ReadDevice(IDevice device, string? defaultDeviceId, HashSet<string> found)
    {
        device.GetId(out var deviceId);
        if (!_deviceNames.TryGetValue(deviceId, out var deviceName))
        {
            deviceName = ReadDeviceFriendlyName(device);
            _deviceNames[deviceId] = deviceName;
        }

        var iid = typeof(ISessionManager).GUID;
        device.Activate(ref iid, ClsctxAll, 0, out var managerObj);
        var manager = (ISessionManager)managerObj;
        try
        {
            manager.GetSessionEnumerator(out var list);
            try
            {
                list.GetCount(out var count);
                for (var i = 0; i < count; i++)
                {
                    object? raw = null;
                    try
                    {
                        list.GetSession(i, out raw);
                        var control = (ISession)raw;
                        control.GetState(out var state);
                        if (state == 2) { continue; } // Expired

                        var system = control.IsSystemSoundsSession() == 0;
                        if (system && !ChannelStrips.IncludeSystemSounds(deviceId, defaultDeviceId, state == 1))
                        {
                            continue;
                        }

                        control.GetSessionInstanceIdentifier(out var instanceId);
                        if (string.IsNullOrEmpty(instanceId)) { continue; }

                        if (_instances.TryGetValue(instanceId, out var existing))
                        {
                            existing.DeviceName ??= deviceName;
                            found.Add(instanceId);
                            continue;
                        }

                        control.GetProcessId(out var pid);
                        if (!system && pid == _selfPid) { continue; }

                        var path = system ? null : ProcessPath(pid);
                        if (!system && ChannelStrips.IsOwnProcess(path)) { continue; }

                        string? sessionDisplay = null;
                        try { control.GetDisplayName(out sessionDisplay); }
                        catch (Exception e) when (Unavailable(e)) { }

                        var name = ResolveFriendlyName(system, path, sessionDisplay, pid);
                        var groupId = ChannelStrips.SessionKey(deviceId, path, system, instanceId);

                        _instances.Add(instanceId, new SessionInstance
                        {
                            InstanceId = instanceId,
                            GroupId = groupId,
                            DeviceId = deviceId,
                            DeviceName = deviceName,
                            Path = path,
                            Name = name,
                            ProcessId = pid,
                            IsSystemSounds = system,
                            Control = control,
                        });
                        found.Add(instanceId);
                        raw = null; // Retained until the next enumeration no longer contains it.
                    }
                    catch (Exception e) when (Unavailable(e)) { }
                    finally { if (raw is not null) { SafeRelease(raw); } }
                }
            }
            finally { SafeRelease(list); }
        }
        finally { SafeRelease(manager); }
    }

    private string ResolveFriendlyName(bool isSystemSounds, string? path, string? sessionDisplay, uint pid)
    {
        if (isSystemSounds) { return "System sounds"; }
        if (!string.IsNullOrWhiteSpace(path))
        {
            if (_friendlyNames.TryGetValue(path, out var cached)) { return cached; }
            string? fileDescription = null;
            string? productName = null;
            try
            {
                var info = FileVersionInfo.GetVersionInfo(path);
                fileDescription = info.FileDescription;
                productName = info.ProductName;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException or FileNotFoundException or ArgumentException) { }

            var resolved = ChannelStrips.SessionDisplayName(false, fileDescription, productName, path, sessionDisplay, pid);
            _friendlyNames[path] = resolved;
            return resolved;
        }
        return ChannelStrips.SessionDisplayName(false, null, null, null, sessionDisplay, pid);
    }

    private static string? ReadDeviceFriendlyName(IDevice device)
    {
        try
        {
            if (device.OpenPropertyStore(0, out var store) != 0 || store is null) { return null; }
            try
            {
                var key = FriendlyNameKey;
                if (store.GetValue(ref key, out var value) != 0) { return null; }
                try { return value.Type == VtLpwstr ? Marshal.PtrToStringUni(value.First) : null; }
                finally { _ = PropVariantClear(ref value); }
            }
            finally { SafeRelease(store); }
        }
        catch (Exception e) when (Unavailable(e)) { return null; }
    }

    private static string? ProcessPath(uint pid)
    {
        if (pid == 0) { return null; }
        var handle = OpenProcess(ProcessQueryLimitedInformation, false, pid);
        if (handle == 0) { return null; }
        try
        {
            var buffer = new char[1024];
            var size = (uint)buffer.Length;
            return QueryFullProcessImageNameW(handle, 0, buffer, ref size) && size > 0
                ? new string(buffer, 0, (int)size)
                : null;
        }
        finally { CloseHandle(handle); }
    }

    private static void SafeRelease(object? com)
    {
        if (com is not null && Marshal.IsComObject(com)) { Marshal.ReleaseComObject(com); }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern nint OpenProcess(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint pid);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryFullProcessImageNameW(nint process, uint flags, [Out] char[] name, ref uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(nint handle);

    [DllImport("ole32.dll")]
    private static extern int PropVariantClear(ref PropVariant value);

    [StructLayout(LayoutKind.Sequential)]
    private struct PropertyKey(Guid format, uint id)
    {
        public Guid Format = format;
        public uint Id = id;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PropVariant
    {
        public ushort Type;
        public ushort Reserved1, Reserved2, Reserved3;
        public nint First, Second;
    }

    // SDK vtable order, including the inherited slots of IAudioSessionManager2 and
    // IAudioSessionControl2. Unused slots have no callers. LPWStr out parameters are
    // freed by the COM marshaller. GetSession returns the base control, then QI for v2.
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    private class DeviceEnumerator { }

    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IDeviceEnumerator
    {
        void EnumAudioEndpoints(int flow, uint mask, out IDevices devices);
        [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IDevice? device);
    }

    [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IDevices
    {
        void GetCount(out uint count);
        void Item(uint index, out IDevice device);
    }

    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IDevice
    {
        void Activate(ref Guid iid, uint context, nint parameters, [MarshalAs(UnmanagedType.IUnknown)] out object instance);
        [PreserveSig] int OpenPropertyStore(uint access, out IPropertyStore? store);
        void GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
    }

    [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPropertyStore
    {
        [PreserveSig] int GetCount(out uint count);
        [PreserveSig] int GetAt(uint index, out PropertyKey key);
        [PreserveSig] int GetValue(ref PropertyKey key, out PropVariant value);
    }

    [ComImport, Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISessionManager
    {
        void GetAudioSessionControl();
        void GetSimpleAudioVolume();
        void GetSessionEnumerator(out ISessionList list);
    }

    [ComImport, Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISessionList
    {
        void GetCount(out int count);
        void GetSession(int index, [MarshalAs(UnmanagedType.IUnknown)] out object control);
    }

    [ComImport, Guid("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISession
    {
        void GetState(out int state);
        void GetDisplayName([MarshalAs(UnmanagedType.LPWStr)] out string name);
        void SetDisplayName();
        void GetIconPath();
        void SetIconPath();
        void GetGroupingParam();
        void SetGroupingParam();
        void RegisterAudioSessionNotification();
        void UnregisterAudioSessionNotification();
        void GetSessionIdentifier();
        void GetSessionInstanceIdentifier([MarshalAs(UnmanagedType.LPWStr)] out string id);
        void GetProcessId(out uint pid);
        [PreserveSig] int IsSystemSoundsSession();
    }

    [ComImport, Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISimpleAudioVolume
    {
        void SetMasterVolume(float volume, ref Guid context);
        void GetMasterVolume(out float volume);
        void SetMute([MarshalAs(UnmanagedType.Bool)] bool mute, ref Guid context);
        void GetMute([MarshalAs(UnmanagedType.Bool)] out bool mute);
    }

    [ComImport, Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMeter
    {
        [PreserveSig] int GetPeakValue(out float peak);
    }
}
