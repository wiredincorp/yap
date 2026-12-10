using MicChain.EngineClient;

namespace MicChain.App;

/// <summary>
/// Owns the chain being edited and how it reaches the engine, apart from WinUI and the transport.
/// The rules:
/// <list type="bullet">
/// <item>An edit marks the draft dirty. Once the editor's debounce elapses, it is a pending update.</item>
/// <item>One chain request is in flight at a time. Its reply replaces the draft only when no newer
/// edit arrived meanwhile; a newer edit stays in the editor and becomes the next pending update.</item>
/// <item>External engine state replaces the draft only while it is clean and nothing is in flight.</item>
/// <item>A preset load replaces the draft with the engine's reply, newer edits included.</item>
/// <item>Connecting shows the engine's chain; unsent edits from before do not survive a reconnect.</item>
/// </list>
/// Every call happens on the UI thread. <see cref="Replaced"/> tells the editor what to show.
/// </summary>
internal sealed class ChainDraft(Func<AudioState, ChainConfig?>? selectChain = null)
{
    private static readonly ChainConfig Empty = new(false, []);
    private long _revision;
    private bool _debounced;
    private bool _connected;
    private object? _request;

    /// <summary>The draft changed under the editor; show this chain.</summary>
    public event Action<ChainConfig>? Replaced;

    /// <summary>The chain the editor shows, including edits the engine has not acknowledged.</summary>
    public ChainConfig Draft { get; private set; } = Empty;

    /// <summary>The engine's chain as last reported.</summary>
    public ChainConfig Applied { get; private set; } = Empty;

    /// <summary>The draft holds edits the engine has not acknowledged.</summary>
    public bool IsDirty { get; private set; }

    /// <summary>A chain request is waiting for the engine.</summary>
    public bool IsSending => _request is not null;

    /// <summary>A debounced edit is ready to send and nothing is in flight.</summary>
    public bool HasPendingUpdate => _connected && _request is null && IsDirty && _debounced;

    /// <summary>A new engine connection: its chain becomes the draft.</summary>
    public void Connect(AudioState state)
    {
        _connected = true;
        _request = null;
        Applied = ChainOf(state);
        Replace(Applied, force: true);
    }

    /// <summary>The engine went away. A reply still in flight is ignored; the draft stays shown.</summary>
    public void Disconnect()
    {
        _connected = false;
        _request = null;
        _debounced = false;
    }

    /// <summary>The user changed the chain in the inline or a popped-out editor.</summary>
    public void Edit(ChainConfig chain)
    {
        Draft = chain;
        _revision++;
        IsDirty = true;
        _debounced = false;
    }

    /// <summary>The editor's debounce elapsed since the last edit.</summary>
    public void DebounceElapsed() => _debounced = IsDirty;

    /// <summary>Engine state from an event or another command.</summary>
    public void Observe(AudioState state)
    {
        if (!_connected) { return; }
        Applied = ChainOf(state);
        if (!IsDirty && _request is null) { Replace(Applied); }
    }

    /// <summary>Drops unsent edits and shows the engine's chain again.</summary>
    public void Discard() => Replace(Applied, force: true);

    /// <summary>
    /// Sends the draft when an update is pending, or at once when <paramref name="immediately"/>.
    /// Null when nothing was sent or the reply no longer matters.
    /// </summary>
    public Task<AudioState?> ApplyAsync(Func<ChainConfig, Task<AudioState>> send, bool immediately = false)
    {
        if (!_connected || _request is not null || (!immediately && !HasPendingUpdate)) { return Task.FromResult<AudioState?>(null); }
        var draft = Draft;
        _debounced = false;
        return SendAsync(() => send(draft), replaceDraft: false);
    }

    /// <summary>Runs a command that replaces the engine's whole chain, such as loading a preset.</summary>
    public Task<AudioState?> ReplaceAsync(Func<Task<AudioState>> load) =>
        !_connected || _request is not null ? Task.FromResult<AudioState?>(null) : SendAsync(load, replaceDraft: true);

    private async Task<AudioState?> SendAsync(Func<Task<AudioState>> send, bool replaceDraft)
    {
        var request = new object();
        var revision = _revision;
        _request = request;
        try
        {
            var state = await send();
            if (!ReferenceEquals(_request, request)) { return null; }
            Applied = ChainOf(state);
            if (replaceDraft) { Replace(Applied, force: true); }
            else if (_revision == revision) { Replace(Applied); }
            return state;
        }
        finally
        {
            if (ReferenceEquals(_request, request))
            {
                _request = null;
                // External state that arrived while this was in flight shows now.
                if (!IsDirty) { Replace(Applied); }
            }
        }
    }

    private void Replace(ChainConfig chain, bool force = false)
    {
        var changed = !Same(Draft, chain);
        Draft = chain;
        IsDirty = _debounced = false;
        if (force || changed) { Replaced?.Invoke(chain); }
    }

    private static bool Same(ChainConfig a, ChainConfig b) => a.Bypassed == b.Bypassed && a.Effects.SequenceEqual(b.Effects);

    private ChainConfig ChainOf(AudioState state) =>
        (selectChain is null ? state.Settings.Chain : selectChain(state)) ?? Empty;
}
