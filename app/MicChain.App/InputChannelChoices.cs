using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// One way to take the input device's channels, as offered in the menus:
/// <paramref name="Channel"/> is the 0-based input for <see cref="InputChannels.Mono"/>.
/// </summary>
public sealed record InputChannelChoice(InputChannels Mode, int Channel, string Label)
{
    public override string ToString() => Label;
}

/// <summary>
/// The input channel choices for a device, in plain words, and the configuration each one
/// sends. A microphone is one channel: on an interface with two inputs it arrives on one
/// side only, so mono is the default and comes first.
/// </summary>
public static class InputChannelChoices
{
    /// <summary>
    /// Every input alone, then the first two mixed and as they are. A device with one
    /// channel has nothing to choose: it is on both sides in every mode.
    /// <paramref name="current"/> keeps a saved input the device does not show listed.
    /// </summary>
    public static IReadOnlyList<InputChannelChoice> For(int channels, AudioSettings? current = null)
    {
        var inputs = Math.Max(channels, 1);
        if (current is { InputChannels: InputChannels.Mono, CaptureChannel: { } saved })
        {
            inputs = Math.Max(inputs, saved + 1);
        }
        var choices = new List<InputChannelChoice>();
        for (var input = 0; input < inputs; input++)
        {
            choices.Add(new(InputChannels.Mono, input, $"Mono · Input {input + 1}"));
        }
        if (channels >= 2)
        {
            var pair = channels == 2 ? "Both" : "Inputs 1 + 2";
            choices.Add(new(InputChannels.Mix, 0, $"Mono · {pair} mixed"));
            choices.Add(new(InputChannels.Stereo, 0, channels == 2 ? "Stereo" : "Stereo · Inputs 1 + 2"));
        }
        return choices;
    }

    /// <summary>The index in <paramref name="choices"/> that <paramref name="settings"/> runs, or -1.</summary>
    public static int IndexOf(IReadOnlyList<InputChannelChoice> choices, AudioSettings settings)
    {
        for (var i = 0; i < choices.Count; i++)
        {
            var choice = choices[i];
            if (choice.Mode != settings.InputChannels) { continue; }
            if (choice.Mode != InputChannels.Mono || choice.Channel == (settings.CaptureChannel ?? 0)) { return i; }
        }
        return -1;
    }

    /// <summary>
    /// The channel count of the input: the running stream's, otherwise the selected device's
    /// (the Windows default recording device when it follows the default), otherwise null.
    /// </summary>
    public static int? Channels(AudioState? state, IReadOnlyList<AudioDevice> devices)
    {
        if (state?.Streams?.Capture.Channels is > 0 and var running) { return running; }
        var id = state?.Settings.CaptureDeviceId;
        var device = id is null
            ? devices.FirstOrDefault(d => d.Flow == DataFlow.Capture && d.IsDefault)
            : devices.FirstOrDefault(d => d.Flow == DataFlow.Capture && string.Equals(d.Id, id, StringComparison.OrdinalIgnoreCase));
        return device?.MixFormat?.Channels is > 0 and var channels ? channels : null;
    }

    /// <summary>
    /// The input channel part of a configuration: mono names its input; the other modes keep
    /// the saved one, so going back to mono returns to it.
    /// </summary>
    public static (int? CaptureChannel, InputChannels Mode) Selection(InputChannelChoice choice, int? savedChannel) =>
        choice.Mode == InputChannels.Mono ? (choice.Channel, choice.Mode) : (savedChannel, choice.Mode);

    /// <summary>Switches only the input channels, leaving everything else as <paramref name="settings"/> has it.</summary>
    public static AudioConfiguration Configuration(AudioSettings settings, InputChannelChoice choice)
    {
        var (channel, mode) = Selection(choice, settings.CaptureChannel);
        return new(settings.CaptureDeviceId, settings.RenderDeviceId, channel, settings.GainDb,
            settings.Muted, settings.LowLatency, settings.MonitorEnabled, settings.MonitorDeviceId, InputChannels: mode);
    }
}
