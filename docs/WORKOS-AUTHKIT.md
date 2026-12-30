# Signing in with WorkOS AuthKit

yap uses [WorkOS AuthKit](https://workos.com/docs/authkit) for
[community presets](COMMUNITY-PRESETS.md). This is how yap uses it, how to
set it up, and what WorkOS's own pages say about it.

**Staging is configured.** The local Worker reached the yap AuthKit sign-in page
with PKCE. A simulated refusal returned to the app callback without a code.
The automated sign-in tests use `community-api/dev/workos.mjs`. Test email codes,
passkeys and sign-out separately in the desktop app.

## How it works

```
yap                       Worker                          WorkOS
 │ opens the browser ──▶ /v1/auth/start ───────────────▶ AuthKit's page
 │                                                        passkey, email code
 │                       /v1/auth/callback ◀──────────── code
 │                         trades it, checks the token ─▶
 │ 127.0.0.1 ◀────────── a code of ours, good once
 │ POST /v1/session ───▶ a random token, 90 days
 ▼
Windows' Credential Manager
```

| Choice | Why |
|---|---|
| System browser and 127.0.0.1 | [RFC 8252](https://www.rfc-editor.org/rfc/rfc8252). yap never sees a password or passkey |
| PKCE twice: app to Worker, Worker to WorkOS | A code that leaks is worth nothing without its verifier |
| The Worker is WorkOS's client, not the app | The app holds no key and no WorkOS token, and WorkOS needs only one redirect address |
| Tokens of our own | Checking one reads D1, not WorkOS. What the Worker gets from WorkOS is thrown away after the check |
| The account hangs on `user_…` | It stays when the email changes. D1 never gets the email |
| No SDK | yap is Rust and the Worker TypeScript. The .NET one's `PublicWorkOSClient` makes the same address and PKCE pair. The Worker needs four requests |
| AuthKit, not [WorkOS Connect](https://workos.com/docs/authkit/connect) | Connect is for letting other apps sign in with yap |

The Worker takes a token only if all of this is right: signed with RS256 by a key from
WorkOS's list for this client, `iss` as in its discovery page, `client_id` is yap's,
`exp` and `iat`, `sub` is the user WorkOS named next to it, `sid` is a session. There is
no `aud` to check. A session made by impersonation from the dashboard is refused.

Moderators are a role in D1, not a claim: nobody becomes one through WorkOS.

### How a session ends

| What happens | What it does |
|---|---|
| "Sign out" in yap | The token goes from Windows and D1. The browser opens `/v1/auth/end`, which ends WorkOS's session too |
| Signed out in WorkOS's dashboard | `session.revoked` deletes the token in D1. yap says "Sign in again." |
| Deleted in WorkOS's dashboard | `user.deleted` deletes the account and its presets |
| "Delete account" in yap | Deleted at WorkOS first, then in D1. If WorkOS doesn't answer, nothing is gone |
| 90 days | Sign in again |

The two events reach only an address on the internet, so on a PC they are tested with
messages signed the way WorkOS signs them.

## Setting up staging

Use `node community-api/dev/staging.mjs` to recheck the saved public client ID and
callback. Then run `pwsh bench/community-demo.ps1 -Staging`. The service and database
run locally. WorkOS handles sign-in online.

To verify the settings in the [dashboard](https://dashboard.workos.com), follow these steps.

1. Select the existing **yap** project and its **Staging** environment. Leave
   Production and the other projects alone.
2. In yap's staging environment, open the one application under *Applications*, and its
   *Redirects* tab:
   - Redirect URI `http://127.0.0.1:8798/v1/auth/callback`
   - Sign-out URI `http://127.0.0.1:8798/v1/auth/ended`, as the default
3. Under *Authentication*, turn on **Passkey** and **Magic Auth**, and turn off
   **Password**. Magic Auth, a code by email, is the way back in for somebody who loses
   their passkey. Google and the like are optional. Leave SSO and MFA alone.
4. If the client changes, copy that application's client ID (`client_…`) and run
   `node community-api/dev/staging.mjs client_…`. It asks WorkOS whether it knows the
   client and the redirect address, says what is missing, and only then keeps the ID in
   `community-api/dev/staging.json`. The ID isn't secret: every sign-in shows it in the
   browser. **Don't copy an API key.** On a PC none is needed.
5. In the test window, choose **Ctrl+K → Browse community presets → Yours → Sign in**.

On this Windows PC, local workerd lost HTTPS connections to WorkOS. For staging,
Wrangler sends discovery, public-key lookup and token exchange through Node's
HTTPS client. Only the expected methods and exact WorkOS URLs are allowed.
The Worker still checks the token. The production Worker does not use this adapter.

What to look at then: a passkey made and used, an email code (`[STAGING]` is in the
subject), Cancel, "Sign out" and signing in as somebody else, the same person getting the
same name. Without an API key, "Delete account" doesn't delete the test user at WorkOS;
do that in the dashboard.

Staging is not for real users under WorkOS's terms.

WorkOS has no way to make the project without somebody signed in: its CLI and its
[MCP server](https://workos.com/docs/mcp.md) both act as a dashboard account. The CLI can
also make an "unclaimed" environment without an account. yap doesn't use that: tying it to
an account later can't be undone.

## Before the public

Not done, and not to be done without a decision:

1. **Billing information.** WorkOS opens a production environment only with it, although
   AuthKit costs nothing up to 1M active users a month.
2. **The address, before the first user.** `….authkit.app` with a name of one's own is free,
   but only in production, so it **can't be reserved from staging**. A name has 4 to 63
   lowercase letters, digits or hyphens: `yap` is too short, `yap-app` or `yap-presets`
   would do. Nobody has looked whether they are free. Changing it later signs everybody
   out and **breaks every passkey**.
3. Redirect URI `https://<the service>/v1/auth/callback`, Sign-out URI
   `https://<the service>/v1/auth/ended`, and the same ways to sign in as in staging.
4. A webhook to `https://<the service>/v1/auth/events` for `session.revoked` and
   `user.deleted`.
5. The client ID in `WORKOS_CLIENT_ID` in `wrangler.jsonc`. Then
   `npx wrangler secret put WORKOS_API_KEY` and
   `npx wrangler secret put WORKOS_WEBHOOK_SECRET`, which ask for the value and show it
   nowhere. Without both, and an address in `CONTACT`, the Worker lets nobody sign in.
6. WorkOS in the privacy text: it keeps the email.

## What WorkOS says

Read on 2026-12-25. Most pages under `/docs` are there as Markdown with `.md` at the end,
listed in [llms.txt](https://workos.com/llms.txt).

**[Projects](https://workos.com/docs/authkit/projects.md)**

> Staging is always included; production is added by default but can be left off and
> unlocked later by adding billing information.

> **Do projects cost extra?** No.

**[Staging and production](https://workos.com/docs/authkit/environments.md)**

> Staging environments are for development and testing only. They are not intended for
> customer-facing traffic under the Terms of Service.

> Production requires adding billing information in the WorkOS Dashboard.

> | Feature | Staging | Production |
> |---|---|---|
> | Redirect URIs | Allows `http://` and `localhost` for local development | Requires `https://` for web apps; `http://127.0.0.1` is still allowed for native clients |

**[Passkeys](https://workos.com/docs/authkit/passkeys.md)**

> Passkeys are bound to the domain they were registered on.

> Hosted AuthKit does not currently provide a self-service screen to view, rename, add
> another, or remove passkeys after enrollment.

> Passkey authentication is currently only available with the hosted UI in AuthKit.

**[Magic Auth](https://workos.com/docs/authkit/magic-auth.md)**

> a unique, six digit one-time-use code sent to their email inbox

**[Names on authkit.app](https://workos.com/blog/authkit-custom-subdomains)**, from
November 20, 2026

> **Production environments only, for now.** Sandbox environments keep their generated
> address.

> Changing it signs users out, and passkeys registered on the old address stop working.

**[Address to sign in at, PKCE](https://workos.com/docs/reference/authkit/authentication/get-authorization-url.md)**

> The only valid PKCE code challenge method is `"S256"`.

**[Tokens](https://workos.com/docs/reference/authkit/session-tokens.md)**

> With the default issuer mode, use the exact `issuer` from this metadata to validate the
> token.

> AuthKit access tokens do not include an `aud` claim by default. To bind validation to a
> specific application, compare `client_id` with that application's client ID.

**[Webhooks](https://workos.com/docs/events/data-syncing/webhooks.md)**

> The URL must use HTTPS, and its hostname must resolve to a publicly routable IP address.

Also used: [signing out](https://workos.com/docs/reference/authkit/logout.md),
[deleting a user](https://workos.com/docs/reference/authkit/user/delete.md),
[impersonation](https://workos.com/docs/authkit/impersonation.md),
[social login](https://workos.com/docs/authkit/social-login.md),
[the .NET SDK](https://workos.com/docs/sdks/dotnet.md),
[prices](https://workos.com/pricing) (a domain of one's own is $99 a month; yap doesn't
use one), [PKCE, RFC 7636](https://www.rfc-editor.org/rfc/rfc7636).

The pages were found and read with [Firecrawl](https://docs.firecrawl.dev/sdks/cli), and
taken from WorkOS's own Markdown where there is some. To read one again:

```
npx firecrawl-cli scrape https://workos.com/docs/authkit/passkeys --only-main-content
```
