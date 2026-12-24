# Setup guide and sound check

The setup guide walks someone who has just installed yap from "nothing happens"
to "Discord hears my processed voice" in six short steps. Each step asks for one
decision and can be skipped. The guide only changes what the main window can
change, through the same code, and uses the same words.

It is [`ui-gpui/src/guide.rs`](../ui-gpui/src/guide.rs): a card over the window,
with everything behind it dimmed. Open it again from **Settings › About** or with
`Ctrl+K`. `Esc` or the cross closes it, and `Enter` moves on.

## Steps

| # | Step | The one decision |
|---|---|---|
| 1 | Welcome to yap | Start, or skip |
| 2 | Your microphone | Which mic, with a live meter and the level check |
| 3 | What will you use yap for? | Which pages and effects to show |
| 4 | Your sound | A starting preset, and the sound check |
| 5 | Be heard in other apps | Which virtual cable, and the mic to choose in Discord |
| 6 | All set | Open yap, or go back to a step that needs work |

The microphone step starts audio so there is a level to see. Without a virtual
cable the output is the speakers, so it mutes the output first. Closing the guide
always undoes that mute, and stops the audio it started if there is still no
cable to play to.

**What will you use yap for?** starts from what is shown now, so going on without
touching it changes nothing. Talking always stays. Streaming and recording is the
Mixer and Soundboard pages. Singing is Tune, and is left out in a copy of yap
without it. Hiding something never changes the sound: if Tune is already in use,
yap says so and offers to remove it.

Picking a sound replaces the current effects, and the step says so when there are
any.

## The checks

Both are also in **Settings › Audio** and in search.

- **Mic level** measures five seconds of talking (`level.check`) and suggests more
  or less gain. yap does not change the gain by itself.
- **Sound check** records ten seconds of the finished voice and plays them back
  (`soundCheck.*`), on the listening device or the Windows default output.

## Latency and stability

The guide does not touch buffer size, exclusive mode or ASIO. The engine's *Auto*
setting stays as it is. If a later version adds any of them, it must show them as
an option with the safe default selected and a one-line explanation of the
trade-off.

## First run

`SetupGuideSeen` in `ui.json` decides whether the guide opens by itself:

| ui.json | Meaning | Guide |
|---|---|---|
| missing | fresh install | shown once |
| no `SetupGuideSeen` | written by an older yap | not shown |
| `false` | fresh install whose guide never opened | shown |
| `true` | shown before | not shown |

It is set to `true` as soon as the guide opens, so closing yap halfway does not
bring the guide back unasked.
