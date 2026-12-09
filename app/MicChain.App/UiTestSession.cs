using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>Opt-in native test isolation; normal launches retain legacy identities.</summary>
internal static class UiTestSession
{
    private static readonly string? Id = Guid.TryParseExact(Environment.GetEnvironmentVariable("YAP_UI_TEST_SESSION"),"N",out var id) ? id.ToString("N") : null;
    /// <summary>Layout checks run without first-run notices, which depend on the machine's devices.</summary>
    public static bool Active => Id is not null;
    /// <summary>
    /// Opt-in for a test session: a JSON file of cable endpoints (see
    /// <see cref="CableSetup.ParseEndpoints"/>) that replaces Windows' own, so the
    /// cable notice can be checked without reading or changing real endpoints.
    /// Ignored outside a test session.
    /// </summary>
    public static string? CableEndpointsFile => Id is not null
        && Environment.GetEnvironmentVariable("YAP_UI_TEST_CABLE_ENDPOINTS") is { Length: > 0 } path ? path : null;
    /// <summary>
    /// Opt-in for a test session: YAP_UI_TEST_ANIMATIONS=0 turns yap's own
    /// motion off, as Windows' "Animation effects" setting does, so that path
    /// can be checked without changing the setting. Ignored outside a test session.
    /// </summary>
    public static bool AnimationsOff => Id is not null && Environment.GetEnvironmentVariable("YAP_UI_TEST_ANIMATIONS") == "0";
    /// <summary>Notices that depend on the machine show normally, or in a test session that injected what they depend on.</summary>
    public static bool ShowsMachineNotices => Id is null || CableEndpointsFile is not null;
    public static string InstanceKey => Id is null ? "MicChain" : $"MicChain.UiTest.{Id}";
    public static EngineLaunchOptions? EngineOptions => Id is null ? null : new()
    {
        PipeName=$"MicChain.UiTest.{Id}",
        SettingsPath=Path.Combine(Path.GetDirectoryName(UiPreferences.FilePath)!,"settings.json"),
        ExitWhenIdle=true
    };
}
