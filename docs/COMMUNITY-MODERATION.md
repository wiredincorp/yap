# Moderating community presets

How a preset gets hidden, looked at and decided on. All of it runs on a PC today; nothing
is online. The rules themselves are not final yet.

## The way of a preset

```
draft ──share──▶ live ──3 people report it──▶ hidden ──▶ a moderator looks
   │                                             ▲         ├─ restore: live again
   └──share, with a word that needs a look───────┘         ├─ remove: taken down, with a reason
                                                           └─ ban: its creator is out
```

| Step | What happens |
|---|---|
| Report | Signed-in people with a name, one of five reasons, 20 a day. One person counts once |
| Hidden | By itself after three people. The creator reads that it was automatic and that somebody will look |
| Queue | `GET /v1/moderation`: the longest wait first, at most 100, with reports by reason and how often its creator was taken down |
| Look | `GET /v1/moderation/{id}`: everything in it, hidden or not, and what was done before |
| Decide | `POST /v1/moderation/{id}` with `{"action", "reason", "revision"}` |

What keeps decisions fair:

- **Remove** and **ban** need a reason. For what was taken down, the creator reads it next
  to the preset, with the address to write to (`CONTACT` in `wrangler.jsonc`).
- `revision` is the version that was looked at. If its creator changed it since, the
  answer is 409 and nothing happens. The tool always sends it.
- Nobody decides about their own preset. Moderators can't be banned; take their role away
  first.
- What was found to be fine can't be hidden again by the same people, until it is changed.
  Three others still can.
- A preset its creator took back stays a draft, whatever a moderator decides.
- Each preset taken down counts, also if its creator deletes it. Restoring it takes the
  count back.

## The tool

yap has no page for moderators. This does the same from a terminal, and signs in through
the browser like yap. The session is only in its memory and ends with `quit`:

```
node community-api/dev/moderate.mjs                                # the service on this PC
node community-api/dev/moderate.mjs --at https://presets.example.com
```

To try it: start `pwsh bench/community-demo.ps1 -Local`, sign in as `mod` in the tool's
browser page, and quit. That account has no name yet, so give it a name and the role
(the service can go on running):

```
cd community-api
npx wrangler d1 execute DB --local --env local --persist-to .local --command "UPDATE accounts SET handle = 'first-look', role = 'moderator' WHERE handle IS NULL"
```

Then report a preset in yap, or share one with "keygen" in its text, and `list`.

## Deciding

| Reported as | Look for | Usually |
|---|---|---|
| `stolen` | The same chain or text under somebody else's name, made earlier | Remove if it is clear. Settings alone are often too little to be anybody's; a name or text can be |
| `offensive` | Hate, threats, sexual content, somebody's private data | Remove. Threats, or anything sexual about children: remove, ban, keep nothing, see below |
| `loud` | Gain at the end, no limiter. The service refuses what adds over 12 dB | Remove if it hurts, or restore |
| `spam` | Ads, addresses, many alike | Remove. Ban who does nothing else |
| `other` | No clue what for | Look at the text, then restore |

- Aim for a day, and an hour for threats and private data.
- Ban for spam accounts, threats, or the third preset taken down. It deletes all they
  shared and **can't be undone**: the account can be opened again by hand, the presets
  are gone.
- When unsure, remove nothing that is only bad taste.
- **A threat to somebody's life or safety goes to the police**, not only off the list
  (DSA, article 18).

## Letters

Two things don't come through yap, but by mail to `CONTACT`:

1. **Somebody without an account reports something.** Needed: which preset, why it is
   illegal, their name and email, and that they mean it. Answer that it arrived, decide,
   and tell them what was decided and what they can do about it (DSA, article 16).
2. **A creator disagrees.** Somebody other than who decided looks again. `restore` puts it
   back. Answer in any case.

Keep these mails six months after the decision, then delete them.

A letter about US copyright has [its own form](https://www.law.cornell.edu/uscode/text/17/512),
and so has the creator's answer: then the preset comes back after 10 to 14 business days
unless they sue. Get advice for the first one.

## What it can't do

- Whoever deletes a hidden preset can share the same again, and it starts without
  reports. The count of what was taken down stays, and the text is checked again.
- Somebody banned can come back with another email.
- A person who is banned reads only "This account can't be used any more." yap should show
  the reason and `CONTACT` there. That needs a change in the app.
- Who reports in yap isn't told what was decided.
- The five reasons have no room for words.
