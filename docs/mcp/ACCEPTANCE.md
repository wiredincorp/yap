# From yap to a real ChatGPT, Claude or Muse: how it gets accepted

What our own tests can't show: that a real app signs in, learns of an analysis
you sent and comes back with a chain you can hear and undo. This is the plan
for that. **Nothing in it has been run yet.**

## First, before anything leaves the PC

The owner says which of these is true. No step below is run on a guess.

- [x] Which web apps: ChatGPT, Claude and Muse (2026-12-26).
- [ ] Which is first, or whether to begin with a program on this PC (Claude Code, Codex, Cursor…).
- [ ] For a web app, which plan, and whether **that account** shows a way to
      add a custom MCP server. Look for it; don't rely on a list of plans.
- [ ] It is a personal account. In a company's workspace an owner may have to
      add it, and could see it.
- [ ] It is fine that the measurements go to that app's company.

What the makers said on 2026-12-26. It changes, so the account decides.

| App | Can add yap | Is told of a new analysis by itself |
|---|---|---|
| Claude, web and desktop | [every plan](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp); one connector on Free; owners add it on Team and Enterprise | not documented: treat as **no** |
| ChatGPT | [Plugins page, Add custom MCP server](https://developers.openai.com/api/docs/guides/developer-mode); reports differ by plan and account | [MCP Events](https://developers.openai.com/plugins/build/mcp-events.md) are described; unknown whether this account has them |
| Muse | guides [disagree](https://dev.to/balaji_seenivasan_654eac4/meta-muse-vs-meta-ai-how-to-connect-an-mcp-server-1dap); Meta documents no sign-in address, ours are [as others saw it](https://github.com/koala73/worldmonitor/issues/9527) | not documented: treat as **no** |
| Programs on this PC | yes, over stdio, with nothing public | only if they subscribe to `yap://jobs` |

So the way that has to work is **asking**: `get_status` names analyses the
agent has not read. Being told is extra.

## Stage 0: here, without an account

Automated, no network, made-up voices. All must pass on the commit to be tried.

| Check | Test |
|---|---|
| New analyses show in `get_status` until read, per agent | `yap-mcp` live tests, `each_agent_reads_an_analysis_for_itself` |
| yap's window hands over numbers and nothing else | `an_analysis_from_the_window_is_taken_and_nothing_else_is` |
| One sent to Claude can't be read by ChatGPT, and the other way round | `yap-mcp` events tests |
| Sign-in, wrong number, stolen code, renewal, sign-out | `yap-mcp` live tests |
| Signed events, retries, refusals | `yap-mcp` events tests |

## Stage 1: a program on this PC

No tunnel, no web account. Best first try, with Claude Code or Codex.

1. The owner connects it with the text from **Use yap in another app**.
2. In **Tune my voice**: choose a file or record, **Show me**, **Send to my AI app**.
3. In the app, in his own words: "I sent you something from yap."
4. **Pass:** it calls `get_status` or `list_jobs`, then `get_job` with that ID,
   without being told the ID.
5. It proposes a chain, he hears it with `listen_to_preview`, a window asks,
   he applies it, then says "undo that".
6. **Pass:** yap's effects equal those from before, compared by the revision in
   `get_chain`.

## Stage 2: a web app that asks

Needs the owner at the PC for the sign-in number, and their yes to run `serve` with
the version under test. The running `mcp.yap.rip` is an older one without this.

1. The owner adds `https://mcp.yap.rip/mcp` in their account and picks the number.
2. As in stage 1, from step 2.
3. **Pass:** all of stage 1, and
   - `history.jsonl` names the app for each change,
   - tools that can be heard by others are not in its list,
   - `yap-mcp pause` stops the next call, and `resume` allows it,
   - after `yap-mcp web-apps forget` it has to sign in again.

## Stage 3: a web app that is told

Only if stage 2 passed, the account has events, and the owner says yes to
`serve --events`.

1. In the app, ask to be told when yap has an analysis. A window on the PC
   shows where messages would go. The owner checks that it is the app's own address.
2. `yap-mcp send-analysis demo.wav polishedRap --to chatgpt`, with a made-up voice.
3. **Pass:** the chat reacts by itself within a minute, exactly once.
4. **Pass:** without `--to`, nothing arrives.
5. If the app never subscribes, this stage is *not supported*, not failed.
   Stage 2 is then how it works with that app.

## What to write down

App, plan, date, version, stage, result, and the lines of `history.jsonl` for
it. No tokens, addresses of callbacks or recordings. Until a stage is written
down here as passed, yap's texts say it was not tried.

| Date | App and plan | Stage | Result |
|---|---|---|---|
| | | | not run yet |

## Going back

`yap-mcp web-apps forget`, stop `serve`, remove the connector in the app.
yap's own effects from before are in the preset "Before last AI change".
