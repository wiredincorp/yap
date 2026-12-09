using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Where the headphone path stands, from the user's side.</summary>
public enum HeadphoneStage { Disconnected, Unsupported, NotSetUp, Off, Starting, Running, Failed }

/// <summary>The one thing the Headphones card offers to do next.</summary>
public enum HeadphoneAction
{
    None,
    /// <summary>Open the device form.</summary>
    SetUp,
    /// <summary>Let the engine make the source the Windows output while the path runs.</summary>
    RouteWindows,
    /// <summary>Windows plays into the cable while the path is off: play on the headphones instead.</summary>
    PlayOnHeadphones,
}

public enum HeadphoneTone { Neutral, Good, Caution, Problem }

/// <summary>What the Headphones card says and offers. <paramref name="Action"/> has <paramref name="ActionLabel"/>.</summary>
public sealed record HeadphoneGuidance(HeadphoneStage Stage, HeadphoneTone Tone, string Message,
    HeadphoneAction Action = HeadphoneAction.None, string? ActionLabel = null)
{
    /// <summary>The source and the headphones, "Cable → Headphones", once both are chosen.</summary>
    public string? Route { get; init; }
}

/// <summary>
/// Plain-language state for the headphone path: whether it is set up, on and
/// actually hearing what Windows plays, and the one fix to offer when it is
/// not. Pure logic: the view shows it, the window carries out the action.
/// </summary>
public static class HeadphoneGuide
{
    public static HeadphoneGuidance Evaluate(bool connected, HeadphoneSettings? settings, HeadphoneState? state, DeviceList devices)
    {
        if (!connected)
        {
            return new(HeadphoneStage.Disconnected, HeadphoneTone.Problem, "The audio engine isn't running. Choose Reconnect at the top of the window.");
        }
        if (settings is null)
        {
            return new(HeadphoneStage.Unsupported, HeadphoneTone.Problem, "This audio engine is too old for headphone EQ. Quit yap from the tray and open it again.");
        }
        if (settings.SourceDeviceId is null || settings.OutputDeviceId is null)
        {
            var note = Cables(devices).Count switch
            {
                0 => "It needs a spare virtual cable, such as VB-CABLE, which isn't installed yet.",
                1 => "It needs a spare virtual cable; yap can use the one you have if your mic doesn't.",
                _ => "It needs a spare virtual cable, one your mic doesn't use.",
            };
            return new(HeadphoneStage.NotSetUp, HeadphoneTone.Neutral,
                $"Run music, games and calls through this chain before they reach your headphones. {note}",
                HeadphoneAction.SetUp, "Set up");
        }

        var source = Name(devices, settings.SourceDeviceId, settings.SourceDeviceName);
        var headphones = Name(devices, settings.OutputDeviceId, settings.OutputDeviceName);
        var route = $"{source} → {headphones}";
        var windows = devices.Devices.FirstOrDefault(d => d.Flow == DataFlow.Render && d.IsDefault);
        var windowsOnSource = windows is not null && Same(windows.Id, settings.SourceDeviceId);

        if (!settings.Enabled)
        {
            return windowsOnSource
                ? new(HeadphoneStage.Off, HeadphoneTone.Caution,
                    $"Off. Windows plays to {source}, which you can't hear while this is off.",
                    HeadphoneAction.PlayOnHeadphones, $"Play on {headphones}") { Route = route }
                : new(HeadphoneStage.Off, HeadphoneTone.Neutral, "Off. Your headphones play as usual.") { Route = route };
        }
        if (state?.Error is { } error)
        {
            var missing = state.Status != AudioStatus.Running && error.Contains("not connected", StringComparison.OrdinalIgnoreCase);
            return new(HeadphoneStage.Failed, HeadphoneTone.Problem,
                missing ? $"{Sentence(error)} Plug it in, or choose another device." : $"Not working: {Sentence(error)}",
                HeadphoneAction.SetUp, "Change devices") { Route = route };
        }
        if (state?.Status != AudioStatus.Running)
        {
            return new(HeadphoneStage.Starting, HeadphoneTone.Neutral, "Starting…") { Route = route };
        }
        if (windowsOnSource)
        {
            return new(HeadphoneStage.Running, HeadphoneTone.Good,
                "On. Everything you hear goes through this chain, your monitor too.") { Route = route };
        }
        // Windows plays somewhere else: only apps sent to the cable come through.
        return new(HeadphoneStage.Running, HeadphoneTone.Caution,
            $"On, but Windows plays to {windows?.Name ?? "another device"}, so only apps you send to {source} come through.",
            HeadphoneAction.RouteWindows, "Send all sound here") { Route = route };
    }

    /// <summary>Playback endpoints of virtual cables, which can be a headphone source.</summary>
    public static IReadOnlyList<AudioDevice> Cables(DeviceList devices) =>
        devices.Devices.Where(d => d.Flow == DataFlow.Render && CableSetup.IsCableDevice(CableSetup.SplitName(d.Name).Device, out _)).ToList();

    /// <summary>
    /// The source to suggest in the device form: the saved one, else a cable
    /// the microphone does not play to.
    /// </summary>
    public static string? SuggestSource(HeadphoneSettings settings, DeviceList devices, string? microphoneOutput) =>
        settings.SourceDeviceId ?? Cables(devices).FirstOrDefault(d => !Same(d.Id, microphoneOutput))?.Id;

    /// <summary>The headphones to suggest: the saved ones, else the Windows output when it is not a cable.</summary>
    public static string? SuggestHeadphones(HeadphoneSettings settings, DeviceList devices) =>
        settings.OutputDeviceId ?? devices.Devices.FirstOrDefault(d => d.Flow == DataFlow.Render && d.IsDefault
            && !CableSetup.IsCableDevice(CableSetup.SplitName(d.Name).Device, out _))?.Id;

    /// <summary>Why the chosen pair cannot work, before the engine is asked, or null.</summary>
    public static string? Problem(string? source, string? headphones, string? microphoneOutput)
    {
        if (source is null || headphones is null) { return "Choose where the sound comes from and your headphones."; }
        if (Same(source, headphones)) { return "Choose two different devices, or the sound would loop."; }
        if (Same(source, microphoneOutput)) { return "Your mic plays to that cable. Choose another one, so other apps don't hear your music."; }
        return null;
    }

    private static string Name(DeviceList devices, string id, string? saved) =>
        devices.Devices.FirstOrDefault(d => Same(d.Id, id))?.Name ?? (saved is null ? "Missing device" : $"{saved} (not connected)");

    private static string Sentence(string text) => text.EndsWith('.') ? text : text + ".";

    private static bool Same(string? left, string? right) => left is not null && string.Equals(left, right, StringComparison.OrdinalIgnoreCase);
}
