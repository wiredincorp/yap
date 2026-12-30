# Community presets

Sharing mic presets with other people: a page in yap, and the service behind it, a
Cloudflare Worker with a D1 database of its own. **The marketplace is local.**
WorkOS staging handles test sign-ins. A yap built as usual has no community page, icon or menu
entry. It gets them only when it is built with the address of a service (see
[Going online](#going-online)).

## Try it

```
cargo build --workspace
pwsh bench/community-demo.ps1           # made-up presets in the app's memory
pwsh bench/community-demo.ps1 -Local    # the real service, on this PC
pwsh bench/community-demo.ps1 -Staging  # the same, signing in at WorkOS for real
```

The script gives yap its own settings, presets and engine, with audio off, so an
installed yap can stay open and is not touched. If nothing is built, it uses the installed
yap's program, from 1.10a on, in the same way. `-Fresh` starts over, `-Light` and
`-Size 400x790` show it light and narrow.

`-Local` needs Node 24 or newer, and once `npm ci` in `community-api` and
`rustup target add wasm32-unknown-unknown`. It opens the service in a window of its own,
with a test sign-in where any name will do; Ctrl+C there stops it. Service and sign-in
listen on 127.0.0.1 only. `-Staging` uses the saved WorkOS staging client ID. See
[Setting up staging](WORKOS-AUTHKIT.md#setting-up-staging). yap says **Demo** or **Local test** on the page, so neither
passes for the real thing.

Use the shop icon to the right of the preset picker on the Mic page, or press
Ctrl+K and choose **Browse community presets**.

## Parts

| Where | What |
|---|---|
| `community/` | The file format, its checks and the API's rules, in Rust |
| `community/wasm/` | The same rules as WebAssembly, for the Worker |
| `community-api/` | The Worker: routes, SQL migrations, sign-in, tests |
| `ui-gpui/src/community_api.rs` | Talks to a service: sign-in, session, waiting after errors |
| `ui-gpui/src/community.rs`, `community_page.rs` | What the page knows, and how it looks |
| `engine/micchain-engine/tests/` | `community_presets`: both validators agree. `old_presets`: see [the gate](#before-an-installer) |

`community/src/service.rs` is the service in memory, for the demo and quick tests.
`community/tests/contract.rs` puts the same questions to it and to the Worker, so the
two can't drift apart.

## The format

`yap.community-preset`, version 1, JSON. The effects are those of yap's own
preset format, with one difference: a plugin is only a class ID, a name, a maker
and a version.

What a package can never have, because a field yap does not know is refused:
a path, a link, plugin settings, a file, a command.

| Limit | |
|---|---|
| Size | 64 KB, checked before it is parsed |
| Effects, EQ bands | 16 and 16 |
| Name, text | 48 and 240 characters, no control or direction characters |
| Tags | up to 4 from a fixed list of 16 |
| Numbers | the ranges of `ChainConfig::validate` |
| Loudness | refused if it can add over 12 dB after its last limiter |

A version yap does not know is refused with a hint to update. A newer version
gets a migration step in `Package::from_value`; nothing guesses.

Plugin settings are left out on purpose. They are opaque data that a plugin
parses itself, can hold a licence or a name, and may be a preset someone sells.

## API

All under `/v1`, JSON both ways. Errors are `{"error": "words for the user"}`. A 429 or
503 says in `Retry-After` when to come back.

| Request | Who | |
|---|---|---|
| `GET /health` | anyone | |
| `GET /presets` | anyone | `q`, `tag`, `plugins=none\|some`, `creator`, `sort=popular\|new\|name`, `limit` (60 at most), `cursor` |
| `GET /presets/{id}` | anyone | The card and the package |
| `POST /presets/{id}/adds` | anyone | Counts an add: once per person who is signed in, never for guests or the creator |
| `GET /auth/start`, `GET /auth/callback` | the browser | Signing in |
| `GET /auth/end`, `GET /auth/ended` | the browser | Signing out at WorkOS too |
| `POST /auth/events` | WorkOS | Somebody was signed out or deleted there. Signed, and at most 5 minutes old |
| `POST /session`, `DELETE /session` | | Trades the browser's code for a session, signs out |
| `GET /me`, `PUT /me`, `DELETE /me` | signed in | The name, picking it, deleting the account |
| `GET /me/presets` | signed in | One's own, drafts too |
| `POST /presets` | signed in | A new draft. The same `Idempotency-Key` never makes a second one |
| `PUT /presets/{id}`, `DELETE /presets/{id}` | owner | |
| `POST /presets/{id}/publish` | owner | Needs `{"mine": true}` |
| `POST /presets/{id}/unpublish` | owner | |
| `POST /presets/{id}/reports` | signed in | `{"reason": …}` |
| `GET /moderation`, `GET /moderation/{id}` | moderator | What waits, and all of one, hidden or not |
| `POST /moderation/{id}` | moderator | `restore`, `remove` or `ban`, see [Moderating](COMMUNITY-MODERATION.md) |

A cursor is a place in the order, not a count, so page 500 costs what page 1 does and
nothing shows twice while presets come and go. Three things keep a request cheap:

- One request looks at 500 presets at most. With rare filters a page can be short, or
  empty, and still have a `next`. The app follows it up to four times, then offers
  "Look further".
- `total` counts to 300, then says there are more.
- A search looks at 300 matches in names and 300 in the rest.

Limits: 120 requests a minute per address without signing in, 30 for signing in, 60
changes a minute and 60 an hour per person, 10 publications and 20 reports a day, 50
presets. The ones per minute are Cloudflare's and rough, the others are exact.

## Signing in

With [WorkOS AuthKit](https://workos.com/docs/authkit): a passkey, or a code by email. The
app opens the system browser and listens on 127.0.0.1 for the answer, with PKCE between app
and Worker, and again between Worker and WorkOS. [WORKOS-AUTHKIT.md](WORKOS-AUTHKIT.md) has
the details, the set-up and WorkOS's own pages.

yap holds no secret of the service. What it keeps is a random token, good for 90 days,
in Windows' Credential Manager. D1 has only its hash. The token never shows up in a
command line, a link or a log.

## Safety

| Risk | What is done |
|---|---|
| A preset names a file to run | No field for it. The path comes from the user's own plugin list, by class ID |
| A plugin that is not there | Left out and named. The rest of the chain stays |
| A fake plugin name | The service's own list decides name and maker. Others say that nobody checked them |
| A link to malware | No links from presets. "Search" opens one fixed search engine, with the words percent-encoded |
| Painfully loud | The limiter rule and the engine's ranges |
| Someone's effects are lost | "Add" never replaces a preset. "Try" asks, saves the present effects as a preset first, and "Go back" loads them |
| yap closes during a try | The saved preset is still there |
| A hostile or broken service | The app checks each package again |
| Changing what isn't yours | Every write asks for the owner in the same SQL statement. A stranger gets 404, so drafts can't be guessed |
| Copies and spam | Same chain is refused, limits, words that need a look, three reports hide |
| Private data gets shared | The form shows exactly what others get. Paths, plugin settings and the names of effects are dropped |

## Data kept about a person

A random ID, the made-up name, WorkOS's IDs for the person and their sessions, dates, and how
often something of theirs was taken down. No email, no address, no plugin list. WorkOS
keeps the email. Logs have method, status and D1 rows, nothing about
who or what. The audit log (who hid or removed what, by ID) goes after 180 days,
and so do reports that were dealt with. Who never picks a name is deleted after 90, at
WorkOS too.

Deleting the account deletes it at WorkOS, and its presets and reports. The name stays taken, so nobody
can pose as that person. Copies that others added stay on their PCs.

## What D1 has to read

D1 bills rows it looks at, not rows it answers with. `node community-api/dev/measure.mjs`
measures them; this is from 2026-12-25 with 100,045 presets (174 MB).

| Request | Rows read | Written |
|---|---|---|
| Popular, first page and next ones | 373, 78 | |
| Newest | 363, 63 | |
| By name | 513, 242 | |
| One tag, a rare tag | 1,180, 1,752 | |
| Tag with plugins, nothing found | 2,102 | |
| Search for a common word, for one letter | 2,298, 3,485 | |
| Search that finds nothing | 4 | |
| Open one | 2 | |
| Sign in | 4 | 5 |
| Save a draft, share it, change it | 24, 8, 22 | 12, 11, 20 |
| Count an add, report | 7, 13 | 4, 9 |
| A moderator's queue of 27, one of them, a decision | 165, 16, 16 | 0, 0, 16 |
| Delete one, delete the account | 23, 38 | 9, 12 |

20,000 presets cost the same, so it does not grow with the list.
`test/plans.test.mjs` asks SQLite for its plan of every one of these queries, and fails
if one walks a table instead of an index.

### When the day is used up

The free plan stops at 5M rows read and 100,000 written a day, **for the whole
Cloudflare account**, until 00:00 UTC. `test/spent.test.mjs` runs the Worker on a D1
that is used up and answers with D1's own errors:

- The Worker answers 503 with `Retry-After` and leaves D1 alone for ten minutes. If only
  writing is used up, reading goes on.
- Nobody is signed out by it. Lists in Cloudflare's cache are shown for up to a day.
- The app waits 15 seconds after a failure, then twice as long each time up to 30
  minutes, by a random bit more, or as long as the service says. "Try again" asks at
  most every 5 seconds, and not before `Retry-After`. Scrolling, filters, a search and
  12 clicks on "Try again" made **2 requests** in all.
- The page says "No answer. Tries again in N minutes." and keeps the list it has. The
  mic, the mixer and one's own presets don't use the service at all.

## Costs

Prices and limits are from the official pages below, read on 2026-12-25, before tax and
without a domain. The rows are measured. The rest is assumed:

| | Low | Middle | High |
|---|---|---|---|
| Visits per person a month | 1 | 3 | 8 |
| List and search pages per visit | 4 | 6 | 10 |
| Presets opened per visit | 1.5 | 2.5 | 5 |
| Presets added per visit | 0.7 | 0.7 | 0.7 |
| Share of people who upload in a month | 0.5% | 1% | 3% |
| Answered from the cache, 10k people | 30% | 15% | 0% |
| Answered from the cache, 1M people | 80% | 65% | 40% |

A page out of the database reads 700 rows: 40% first pages, 35% next ones, 10% tags and
15% searches make 660. CPU is 3 ms a request, which is a guess until it runs at
Cloudflare. Peak is 10 times the average.

| | 10k, low to high | 1M, low to high |
|---|---|---|
| Requests a day | 2k, **9k**, 42k | 208k, **922k**, 4.2M |
| Requests a second at peak | 0.2, **1**, 5 | 24, **105**, 480 |
| Rows read a day | 0.7M, **3.6M**, 19M | 19M, **148M**, 1.1 billion |
| Rows written a day | 1k, **3k**, 8k | 103k, **300k**, 807k |
| Stored after two years | under 0.02 GB | 0.2, **0.4**, 1.3 GB |
| **Cost a month** | **$5** ($0 only for the low case) | $5, **$11**, $55 |

| | Free plan | $5 plan, a month | More costs |
|---|---|---|---|
| Requests | 100,000 a day | 10M | $0.30 a million |
| CPU | 10 ms a request | 30M ms | $0.02 a million ms |
| Rows read | 5M a day | 25 billion | $0.001 a million |
| Rows written | 100,000 a day | 50M | $1 a million |
| Stored | 5 GB, 500 MB a database | 5 GB, 10 GB a database | $0.75 a GB |
| Traffic | free | free | |

**The free plan is for a closed test only.** The middle case at 10,000 people is already
close to its rows, and a single address that searches as fast as it may (120 a minute)
uses up a day in 12 minutes. On the $5 plan the same address would need more than a
month to use up what is included. It is not free at 1M people.

Moderation will cost more than the servers: at 10,000 uploads a month, with 2% needing
two minutes each, about 7 hours a month.

### Budgets

| When | Do |
|---|---|
| Before anyone outside a closed test | The $5 plan |
| Over 15 billion rows read or 7M requests in a month | See what is asked most; raise `CACHE_SECONDS` |
| Over $20 in a month, or something odd | `READ_ONLY` to `1`, lower the limits in `wrangler.jsonc` |
| D1 over 5 GB, or slow at peak | Read copies, then split |
| Sound previews | R2. Nothing needs it now: a preset is under 2 KB, indexes included |

Watch rows read and written in D1's page in the dashboard, and requests and errors in the
Worker's. Each request logs its rows, for one in ten. Set a
[spending limit](https://developers.cloudflare.com/workers/platform/spend-management/)
and a billing alert the first day.

### Why not something else

Workers and D1 were chosen on 2026-12-25, so that yap's traffic has limits of its own.
Nothing here uses Convex. For the record, for 1M people a month:
Supabase came to $125 to $265 (and $2,925 more if all of them sign in), Convex to $24 to
$700. A PC at home costs only power, but is one machine without a second copy on a home
line, so it does for tests and not for the public.

## Going online

None of this has been done. It needs a Cloudflare account, and somebody to decide on it.

Limits and bills are per account, not per database. An account with nothing else in it
keeps yap's traffic, limits and bill apart from everything else.

1. `cd community-api`, `npm ci`, `npx wrangler login`.
2. `npx wrangler d1 create yap-community`, with `--jurisdiction eu` if the data has to stay
   in the EU (it can't be changed later), and put the ID it prints in `database_id` in
   `wrangler.jsonc`. IDs aren't secret.
3. `npx wrangler d1 migrations apply yap-community --remote`.
4. Pick a domain of yap's own in that account, and add
   `"routes": [{ "pattern": "presets.example.com", "custom_domain": true }]`.
5. Set up WorkOS as in [Before the public](WORKOS-AUTHKIT.md#before-the-public). It needs
   billing information there, though it costs nothing at these sizes, and its two secrets.
   Put the address people can write to in `CONTACT`.
6. Pick the name on `authkit.app` now. Changing it later breaks everybody's passkeys.
7. `npx wrangler deploy`, then look at `https://presets.example.com/v1/health`.
8. The first moderator, once signed in:
   `npx wrangler d1 execute yap-community --remote --command "UPDATE accounts SET role = 'moderator' WHERE handle = '…'"`.
9. Build yap with `YAP_COMMUNITY_API=https://presets.example.com` set. Only `https` is
   taken. Without it there is no community page.

A mistake in a migration: D1's
[Time Travel](https://developers.cloudflare.com/d1/reference/time-travel/) goes back 7
days on the free plan and 30 on the paid one.

### Still missing before the public

- Whatever only shows at Cloudflare: CPU time, the cache, the limits per minute,
  WorkOS's messages. All of it has only run in Wrangler on a PC.
- Verify email codes, passkeys, session recovery and sign-out in WorkOS staging.
- A page for moderators in the app. Until then there is a
  [tool](COMMUNITY-MODERATION.md#the-tool).
- Rules and a privacy text. Somebody who knows the law has to read them, and yap has to
  link to them.
- The list of known plugins has three entries. It has to come from somewhere.
- CI runs the Rust side only. The Worker's tests need Node and the wasm target there.

### Before an installer

The page must not ship without the check of plugins on every load
([#61](https://github.com/wiredincorp/yap/pull/61), commit 9f956e1). **The published
1.9.1 does not have it**: its tag is 4e2fecf, before #61. 1.10.0 does.

A version number proves nothing, so ask the engine that is in the installer:

```
git merge-base --is-ancestor 9f956e1 HEAD && echo "has #61"
YAP_ENGINE="C:/path/to/the/unpacked/yap-engine.exe" cargo test -p micchain-engine --test old_presets
```

The test loads a preset that is already on disk and names someone else's file, the way
the app and the tray do. It passes with this branch's engine and fails with 1.9.1's.

## Tests

```
cargo test --workspace
cd community-api && npm run check && npm test    # the Worker, with a real local D1
node community-api/dev/contract.mjs              # the same contract against the Worker
node community-api/dev/measure.mjs --plans       # rows and query plans
```

## Sources

Cloudflare: [Workers prices](https://developers.cloudflare.com/workers/platform/pricing/),
[Workers limits](https://developers.cloudflare.com/workers/platform/limits/),
[D1 prices](https://developers.cloudflare.com/d1/platform/pricing/),
[D1 limits](https://developers.cloudflare.com/d1/platform/limits/),
[D1's errors](https://developers.cloudflare.com/d1/observability/debug-d1/),
[Workers Cache](https://developers.cloudflare.com/workers/cache/),
[limits per minute](https://developers.cloudflare.com/workers/runtime-apis/bindings/rate-limit/),
[R2 prices](https://developers.cloudflare.com/r2/pricing/).
Others: [Supabase prices](https://supabase.com/pricing),
[Convex prices](https://www.convex.dev/pricing),
[WorkOS prices](https://workos.com/pricing) (AuthKit is free to 1M active users a month),
[OAuth for apps, RFC 8252](https://www.rfc-editor.org/rfc/rfc8252),
[PKCE, RFC 7636](https://www.rfc-editor.org/rfc/rfc7636).
