using System.Globalization;
using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>One row in a device list, with the engine's data turned into display text.</summary>
public sealed class DeviceItem
{
    public DeviceItem(AudioDevice device)
    {
        Name = device.Name;
        Glyph = device.Flow == DataFlow.Capture ? "" : ""; // Microphone / Speakers
        Details = DescribeStream(device);
        Roles = DescribeRoles(device);
    }

    public string Name { get; }

    public string Glyph { get; }

    public string Details { get; }

    public string Roles { get; }

    public bool HasRoles => Roles.Length > 0;

    private static string DescribeRoles(AudioDevice device) => (device.IsDefault, device.IsDefaultCommunications) switch
    {
        (true, true) => "Default · Default for communications",
        (true, false) => "Default",
        (false, true) => "Default for communications",
        _ => string.Empty,
    };

    private static string DescribeStream(AudioDevice device)
    {
        if (device.MixFormat is not { } format)
        {
            return "Format unavailable (the device may be in exclusive use)";
        }

        var culture = CultureInfo.CurrentCulture;
        var rate = (format.SampleRate / 1000.0).ToString("0.#", culture);
        var sampleType = format.Float ? "float" : "PCM";
        var text = $"{rate} kHz · {format.Channels} ch · {format.BitsPerSample}-bit {sampleType}";

        if (device.SharedPeriod is { } period && format.SampleRate > 0)
        {
            var defaultMs = FramesToMilliseconds(period.DefaultFrames, format.SampleRate, culture);
            var minMs = FramesToMilliseconds(period.MinFrames, format.SampleRate, culture);
            text += $" · shared-mode buffer {defaultMs} ms (minimum {minMs} ms)";
        }

        return text;
    }

    private static string FramesToMilliseconds(int frames, int sampleRate, CultureInfo culture) =>
        (frames * 1000.0 / sampleRate).ToString("0.##", culture);
}
