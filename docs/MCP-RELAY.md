# mcp.yap.rip: yap's relay for web apps

ChatGPT, Claude and Muse on the web can't start a program on your PC, so they need
an address. `https://mcp.yap.rip/mcp` is the same one for everybody. Behind it is a
small relay ([mcp-relay/](../mcp-relay)) that hands each call on to the PC it is for.

**State:** the relay is built and tested on a PC. It is **not online yet**, and no real
ChatGPT, Claude or Muse account has used it. What is left is [below](#putting-it-online).

## For people who use yap

1. In yap: **Settings › Appearance › Use yap in another app**. Add the helper if it asks,
   pick the app, and under **Connect** press **Turn on and get a code**.
2. Add `https://mcp.yap.rip/mcp` in the app. Its sign-in page asks for the code.
3. The page shows a number. Pick the same one in the window that opens on your PC.

There is no account and no password. It works while yap is open. **Turn off and sign
out web apps** ends it at once. In a terminal: `yap-mcp web-code`, `yap-mcp web-off`.

A code works once, for ten minutes. Never type one that somebody sent you: it would
connect your app to *their* PC.

## How it works

```
web app ──https──> mcp.yap.rip ──> Worker ──> one Durable Object per PC
                                                   ▲
                       yap-mcp online ──WebSocket──┘   (the PC connects out)
```

- **The PC decides everything.** It asks its user, makes the tokens, keeps their hashes
  and checks each call, with the same code as `yap-mcp serve`. Nothing listens on it.
- **A token says which PC it is for.** In front of each is the PC's ID, which the relay
  signed. So the relay finds the PC without a list, and an ID it didn't give out goes
  nowhere.
- **The relay keeps nothing** but the codes, until they are used or ten minutes old. It
  logs no addresses, tokens or contents.
- **The relay draws its own pages.** Anyone can connect something that says it is a PC,
  so nothing a PC sends is shown on yap's address except a number of two digits. Its
  answers go out only as JSON or plain text.
- `yap-mcp online` ends when web apps are turned off, or a minute after yap closes.

### What you trust it with

The relay sees what passes through it: your numbers, effects and plugin names, and the
tokens. So do Cloudflare and Vercel, where it runs. Someone who took the relay over could
make the calls a web app can make. Those never include the sensitive tools, and changes
still ask in a window on your PC unless you allowed them. Audio never leaves the PC.
Anyone who wants no one in between can run [their own tunnel](MCP.md#your-own-address).

## Limits

| What | Limit |
|---|---|
| Calls for one PC | 240 in a minute, 16 at once |
| One call, one answer | 1 MB, 8 MB |
| An answer | within 100 seconds; after that the agent is told to look again |
| New PCs, and tries at a code, from one address | 10 in a minute |
| Code | 8 of 30 letters and digits, so 656 billion |

Cloudflare's [free plan](https://developers.cloudflare.com/durable-objects/platform/pricing/)
allows 100,000 requests a day. A call costs one, and connecting or getting a code one or two.
PCs that only wait cost nothing: their line sleeps. When a day's requests are used up, web
apps fail until 00:00 UTC; nothing is charged. yap and AI apps on the PC don't notice.

## Putting it online

None of this has been done. It needs the owner of the accounts.

1. `npm ci`, `npm run check` and `npm test` in `mcp-relay/`.
2. `npx wrangler login`, then `npx wrangler deploy`. It says the Worker's address,
   `https://yap-mcp-relay.<account>.workers.dev`. Without its secret it lets nobody in.
3. `node -e "console.log(require('crypto').randomBytes(32).toString('base64url'))" | npx wrangler secret put KEY`.
   Changing KEY later signs everybody out.
4. At Vercel, let the rewrite of `mcp.yap.rip` lead to the Worker instead of the tunnel.
   `https://mcp.yap.rip/health` then says `{"ok":true}`.
5. Connect one real account of each app before a yap with this is released.

To stop it: set the variable `OFF` to `1`, or point the rewrite elsewhere.
