using MicChain.App;
using MicChain.EngineClient;
using Xunit;

namespace MicChain.EngineClient.Tests;

/// <summary>
/// The editor's chain ownership with replies held back by hand, so the order of
/// edits, acknowledgments and engine events is exact.
/// </summary>
public sealed class ChainDraftTests
{
    private static ChainConfig Chain(float gainDb, bool bypassed = false) =>
        new(bypassed, [new EffectConfig { Kind = EffectKind.Gain, GainDb = gainDb }]);

    private static AudioState State(ChainConfig chain) =>
        new(AudioStatus.Running, null, new AudioSettings(true, null, null, null, 0, false, false, chain), null);

    private static void Same(ChainConfig expected, ChainConfig actual)
    {
        Assert.Equal(expected.Bypassed, actual.Bypassed);
        Assert.Equal(expected.Effects, actual.Effects);
    }

    /// <summary>A draft that records what the editor was told to show and what went to the engine.</summary>
    private sealed class Harness
    {
        public readonly ChainDraft Draft = new();
        public readonly List<ChainConfig> Shown = [];
        public readonly List<ChainConfig> Sent = [];
        public readonly Queue<TaskCompletionSource<AudioState>> Replies = new();

        public Harness(ChainConfig engine)
        {
            Draft.Replaced += Shown.Add;
            Draft.Connect(State(engine));
            Shown.Clear();
        }

        public void EditAndSettle(ChainConfig chain) { Draft.Edit(chain); Draft.DebounceElapsed(); }

        /// <summary>Sends the pending update; the reply waits for <see cref="Replies"/>.</summary>
        public Task<AudioState?> Send(bool immediately = false) => Draft.ApplyAsync(chain =>
        {
            Sent.Add(chain);
            var reply = new TaskCompletionSource<AudioState>(TaskCreationOptions.RunContinuationsAsynchronously);
            Replies.Enqueue(reply);
            return reply.Task;
        }, immediately);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task DelayedAcknowledgmentKeepsNewerPopOutEditAndSendsItNext(bool newerEditSettledBeforeReply)
    {
        var h = new Harness(Chain(0));
        h.EditAndSettle(Chain(1));
        var first = h.Send();
        Assert.True(h.Draft.IsSending);
        Assert.False(h.Draft.HasPendingUpdate);

        // The popped-out editor changes the same effect while the first reply is delayed.
        h.Draft.Edit(Chain(2));
        if (newerEditSettledBeforeReply) { h.Draft.DebounceElapsed(); }
        // The engine's broadcast for the first chain arrives before its reply.
        h.Draft.Observe(State(Chain(1)));
        Assert.False(h.Draft.HasPendingUpdate);

        h.Replies.Dequeue().SetResult(State(Chain(1)));
        Assert.NotNull(await first);

        Assert.Empty(h.Shown);
        Same(Chain(2), h.Draft.Draft);
        Same(Chain(1), h.Draft.Applied);
        Assert.True(h.Draft.IsDirty);
        Assert.False(h.Draft.IsSending);
        Assert.Equal(newerEditSettledBeforeReply, h.Draft.HasPendingUpdate);

        if (!newerEditSettledBeforeReply)
        {
            Assert.Null(await h.Send());
            h.Draft.DebounceElapsed();
        }
        var second = h.Send();
        Assert.Equal(2, h.Sent.Count);
        Same(Chain(2), h.Sent[1]);
        h.Replies.Dequeue().SetResult(State(Chain(2)));
        Assert.NotNull(await second);

        Assert.Empty(h.Shown);
        Same(Chain(2), h.Draft.Draft);
        Assert.False(h.Draft.IsDirty);
        Assert.False(h.Draft.HasPendingUpdate);
    }

    [Fact]
    public async Task AcknowledgmentReplacesDraftWhenNoNewerEditArrived()
    {
        var h = new Harness(Chain(0));
        h.EditAndSettle(Chain(1));
        var send = h.Send();
        // The engine may answer with a chain that differs from what was sent.
        h.Replies.Dequeue().SetResult(State(Chain(1, bypassed: true)));
        await send;

        Same(Chain(1, bypassed: true), Assert.Single(h.Shown));
        Assert.False(h.Draft.IsDirty);
    }

    [Fact]
    public async Task EditsWaitForTheDebounceAndOneRequestAtATime()
    {
        var h = new Harness(Chain(0));
        h.Draft.Edit(Chain(1));
        Assert.Null(await h.Send());
        Assert.Empty(h.Sent);

        h.Draft.DebounceElapsed();
        var send = h.Send();
        h.EditAndSettle(Chain(2));
        Assert.Null(await h.Send());
        Assert.Single(h.Sent);
        h.Replies.Dequeue().SetResult(State(Chain(1)));
        await send;
        Assert.True(h.Draft.HasPendingUpdate);
    }

    [Fact]
    public void ExternalStateReplacesOnlyACleanDraft()
    {
        var h = new Harness(Chain(0));
        h.Draft.Observe(State(Chain(0)));
        Assert.Empty(h.Shown);

        h.Draft.Observe(State(Chain(5)));
        Same(Chain(5), Assert.Single(h.Shown));

        h.Draft.Edit(Chain(6));
        h.Draft.Observe(State(Chain(7)));
        Assert.Single(h.Shown);
        Same(Chain(6), h.Draft.Draft);
        Same(Chain(7), h.Draft.Applied);

        h.Draft.Discard();
        Same(Chain(7), h.Shown[^1]);
        Assert.False(h.Draft.IsDirty);
    }

    [Fact]
    public async Task ExternalStateDuringPresetLoadWaitsForTheReply()
    {
        var h = new Harness(Chain(0));
        var reply = new TaskCompletionSource<AudioState>(TaskCreationOptions.RunContinuationsAsynchronously);
        var load = h.Draft.ReplaceAsync(() => reply.Task);
        h.Draft.Observe(State(Chain(3)));
        Assert.Empty(h.Shown);

        reply.SetResult(State(Chain(4)));
        await load;
        Same(Chain(4), Assert.Single(h.Shown));
    }

    [Fact]
    public async Task PresetLoadReplacesTheDraftIncludingNewerEdits()
    {
        var h = new Harness(Chain(0));
        h.Draft.Edit(Chain(1));
        var reply = new TaskCompletionSource<AudioState>(TaskCreationOptions.RunContinuationsAsynchronously);
        var load = h.Draft.ReplaceAsync(() => reply.Task);
        // An edit from a popped-out editor of the chain the preset is replacing.
        h.EditAndSettle(Chain(2));

        reply.SetResult(State(Chain(9)));
        Assert.NotNull(await load);
        Same(Chain(9), Assert.Single(h.Shown));
        Same(Chain(9), h.Draft.Draft);
        Assert.False(h.Draft.IsDirty);
        Assert.False(h.Draft.HasPendingUpdate);
    }

    [Fact]
    public async Task PresetLoadRebuildsTheEditorEvenWhenTheChainIsUnchanged()
    {
        var h = new Harness(Chain(0));
        var load = h.Draft.ReplaceAsync(() => Task.FromResult(State(Chain(0))));
        await load;
        Same(Chain(0), Assert.Single(h.Shown));
    }

    [Fact]
    public async Task ReconnectIgnoresTheOldReplyAndShowsTheEngineChain()
    {
        var h = new Harness(Chain(0));
        h.EditAndSettle(Chain(1));
        var send = h.Send();
        h.Draft.Edit(Chain(2));

        h.Draft.Disconnect();
        Assert.False(h.Draft.IsSending);
        h.Draft.DebounceElapsed();
        Assert.False(h.Draft.HasPendingUpdate);
        Assert.Null(await h.Draft.ReplaceAsync(() => throw new InvalidOperationException("Not connected.")));

        h.Draft.Connect(State(Chain(8)));
        Same(Chain(8), Assert.Single(h.Shown));
        Assert.False(h.Draft.IsDirty);

        h.Replies.Dequeue().SetResult(State(Chain(1)));
        Assert.Null(await send);
        Same(Chain(8), h.Draft.Draft);
        Same(Chain(8), h.Draft.Applied);
        Assert.Single(h.Shown);
    }

    [Fact]
    public async Task FailedSendKeepsTheEditAndAllowsTheNextOne()
    {
        var h = new Harness(Chain(0));
        h.EditAndSettle(Chain(1));
        var send = h.Send();
        h.Replies.Dequeue().SetException(new EngineException("invalid", "Rejected."));
        await Assert.ThrowsAsync<EngineException>(() => send);

        Assert.False(h.Draft.IsSending);
        Assert.True(h.Draft.IsDirty);
        Assert.False(h.Draft.HasPendingUpdate);
        Same(Chain(1), h.Draft.Draft);
        Assert.Empty(h.Shown);

        h.EditAndSettle(Chain(2));
        Assert.True(h.Draft.HasPendingUpdate);
    }

    [Fact]
    public async Task ApplyNowSendsWithoutWaitingForTheDebounce()
    {
        var h = new Harness(Chain(0));
        h.Draft.Edit(Chain(1));
        var send = h.Send(immediately: true);
        Same(Chain(1), Assert.Single(h.Sent));
        h.Replies.Dequeue().SetResult(State(Chain(1)));
        await send;
        Assert.False(h.Draft.IsDirty);
    }

    [Fact]
    public void ExternalStateIsIgnoredWhileDisconnected()
    {
        var draft = new ChainDraft();
        var shown = new List<ChainConfig>();
        draft.Replaced += shown.Add;
        draft.Observe(State(Chain(5)));
        Assert.Empty(shown);
        Assert.Empty(draft.Applied.Effects);

        var h = new Harness(Chain(0));
        h.Draft.Disconnect();
        h.Draft.Observe(State(Chain(5)));
        Assert.Empty(h.Shown);
        Same(Chain(0), h.Draft.Applied);
    }

    [Fact]
    public async Task NothingIsSentWhileDisconnectedOrWhileARequestIsInFlight()
    {
        var h = new Harness(Chain(0));
        h.Draft.Edit(Chain(1));
        h.Draft.Disconnect();
        Assert.Null(await h.Send(immediately: true));
        Assert.Empty(h.Sent);

        h.Draft.Connect(State(Chain(0)));
        h.Draft.Edit(Chain(1));
        var send = h.Send(immediately: true);
        Assert.Null(await h.Send(immediately: true));
        Assert.Null(await h.Draft.ReplaceAsync(() => throw new InvalidOperationException("Not sent.")));
        Assert.Single(h.Sent);

        h.Replies.Dequeue().SetResult(State(Chain(1)));
        Assert.NotNull(await send);
    }

    [Fact]
    public async Task ExternalStateDuringAFailedApplyOfACleanDraftShowsAfterwards()
    {
        var h = new Harness(Chain(0));
        var send = h.Send(immediately: true);
        h.Draft.Observe(State(Chain(5)));
        Assert.Empty(h.Shown);

        h.Replies.Dequeue().SetException(new EngineException("invalid", "Rejected."));
        await Assert.ThrowsAsync<EngineException>(() => send);
        Same(Chain(5), Assert.Single(h.Shown));
        Same(Chain(5), h.Draft.Draft);
        Assert.False(h.Draft.IsSending);
    }

    [Fact]
    public async Task ExternalStateDuringAFailedPresetLoadShowsAfterwards()
    {
        var h = new Harness(Chain(0));
        var reply = new TaskCompletionSource<AudioState>(TaskCreationOptions.RunContinuationsAsynchronously);
        var load = h.Draft.ReplaceAsync(() => reply.Task);
        h.Draft.Observe(State(Chain(5)));
        Assert.Empty(h.Shown);

        reply.SetException(new EngineException("invalid", "No such preset."));
        await Assert.ThrowsAsync<EngineException>(() => load);
        Same(Chain(5), Assert.Single(h.Shown));
    }

    [Fact]
    public async Task AFailedPresetLoadKeepsTheEdits()
    {
        var h = new Harness(Chain(0));
        h.Draft.Edit(Chain(1));
        var reply = new TaskCompletionSource<AudioState>(TaskCreationOptions.RunContinuationsAsynchronously);
        var load = h.Draft.ReplaceAsync(() => reply.Task);

        reply.SetException(new EngineException("invalid", "No such preset."));
        await Assert.ThrowsAsync<EngineException>(() => load);
        Same(Chain(1), h.Draft.Draft);
        Assert.True(h.Draft.IsDirty);
        Assert.Empty(h.Shown);
    }

    [Fact]
    public async Task AnOldReplyAfterReconnectLeavesTheNewRequestInFlight()
    {
        var h = new Harness(Chain(0));
        h.EditAndSettle(Chain(1));
        var old = h.Send();
        h.Draft.Disconnect();
        h.Draft.Connect(State(Chain(8)));

        h.EditAndSettle(Chain(2));
        var current = h.Send();
        Assert.Equal(2, h.Sent.Count);
        h.Replies.Dequeue().SetResult(State(Chain(1)));
        Assert.Null(await old);
        Assert.True(h.Draft.IsSending);
        Same(Chain(2), h.Draft.Draft);

        h.Replies.Dequeue().SetResult(State(Chain(2)));
        Assert.NotNull(await current);
        Assert.False(h.Draft.IsSending);
        Same(Chain(2), h.Draft.Applied);
    }
}
