namespace MicChain.App;

/// <summary>How a notification reads: its icon and colour, how long it stays, and how a screen reader hears it.</summary>
public enum ToastSeverity { Info, Success, Warning, Error }

/// <summary>
/// One in-app notification: a title, optional details and an optional action.
/// <see cref="Key"/> names a notification that a later one replaces in place
/// (an update check's "Checking…" and then its answer); null stacks.
/// <see cref="Source"/> says where it came from, so a source can take back
/// its own (the mixer clearing a stale failure once a change goes through).
/// </summary>
public sealed record Toast(ToastSeverity Severity, string Title, string? Body = null)
{
    public string? Key { get; init; }
    public string? Source { get; init; }
    public string? ActionLabel { get; init; }
    public Action? Action { get; init; }
    /// <summary>Also raise a Windows notification while yap is in the background (when the user turned them on).</summary>
    public bool Windows { get; init; } = true;
    /// <summary>Show in yap itself; false for what yap already shows in place, such as the engine's error bar.</summary>
    public bool InApp { get; init; } = true;
}

/// <summary>
/// The rules of the notification stack, apart from how it is drawn, so they
/// can be tested: how long each stays, which give way when too many are
/// shown, and the text a screen reader announces.
/// </summary>
public static class ToastPolicy
{
    /// <summary>At most this many show at once; the oldest that can go makes room.</summary>
    public const int MaxVisible = 3;

    /// <summary>
    /// How long a notification stays before it leaves by itself: about five
    /// seconds, a little longer for long text, up to ten. Errors stay until
    /// they are closed (null).
    /// </summary>
    public static TimeSpan? Lifetime(ToastSeverity severity, string title, string? body)
    {
        if (severity == ToastSeverity.Error) { return null; }
        var length = title.Length + (body?.Length ?? 0);
        return TimeSpan.FromSeconds(Math.Clamp(5 + Math.Max(0, length - 60) * 0.05, 5, 10));
    }

    /// <summary>
    /// The index (oldest first) of the notification to remove so a new one
    /// fits, or -1 when there is room. Notifications that stay until closed
    /// (errors) are kept over ones that would leave anyway, unless only they remain.
    /// </summary>
    public static int Evict(IReadOnlyList<ToastSeverity> shown)
    {
        if (shown.Count < MaxVisible) { return -1; }
        for (var i = 0; i < shown.Count; i++)
        {
            if (Lifetime(shown[i], string.Empty, null) is not null) { return i; }
        }
        return 0;
    }

    /// <summary>What a screen reader says: the severity when it matters, then the text.</summary>
    public static string Announcement(Toast toast)
    {
        var prefix = toast.Severity switch
        {
            ToastSeverity.Warning => "Warning: ",
            ToastSeverity.Error => "Error: ",
            _ => string.Empty,
        };
        var text = toast.Body is { Length: > 0 } body ? $"{toast.Title}. {body}" : toast.Title;
        return prefix + text;
    }

    /// <summary>
    /// The severity of a plain message from the mixer, which says it in words:
    /// one that starts with "Couldn't" or "Could not" (or "Can't"/"Cannot") is a warning.
    /// </summary>
    public static ToastSeverity FromMessage(string text)
    {
        var trimmed = text.TrimStart();
        foreach (var start in (string[])["Couldn't", "Couldn’t", "Could not", "Can't", "Can’t", "Cannot"])
        {
            if (trimmed.StartsWith(start, StringComparison.OrdinalIgnoreCase)) { return ToastSeverity.Warning; }
        }
        return ToastSeverity.Info;
    }
}
