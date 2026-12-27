-- Signing in, and what keeps one person from doing too much.

-- A sign-in under way in someone's browser.
CREATE TABLE logins (
  state_hash TEXT PRIMARY KEY,
  -- What the app has to prove when it comes for its session (PKCE).
  challenge TEXT NOT NULL,
  app_state TEXT NOT NULL,
  port INTEGER NOT NULL CHECK (port BETWEEN 1024 AND 65535),
  -- The Worker's own PKCE verifier, for WorkOS.
  verifier TEXT NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX logins_expire ON logins (expires_at);

-- What the browser hands to the app: good once, for a minute.
CREATE TABLE codes (
  code_hash TEXT PRIMARY KEY,
  challenge TEXT NOT NULL,
  account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  workos_session TEXT NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX codes_expire ON codes (expires_at);

-- Only hashes of tokens: whoever reads this table can't use them.
CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  -- The one at WorkOS it began with, so that they end together. It opens nothing.
  workos_session TEXT NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX sessions_account ON sessions (account_id);
CREATE INDEX sessions_workos ON sessions (workos_session);
CREATE INDEX sessions_expire ON sessions (expires_at);

-- How often someone did something in the present stretch of time.
CREATE TABLE usage (
  account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  what TEXT NOT NULL,
  since INTEGER NOT NULL,
  count INTEGER NOT NULL,
  PRIMARY KEY (account_id, what)
) STRICT, WITHOUT ROWID;

-- Presets by the key they were made with, so trying again makes no second one.
CREATE TABLE made (
  account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  body_hash TEXT NOT NULL,
  preset_id INTEGER NOT NULL REFERENCES presets (id) ON DELETE CASCADE,
  at INTEGER NOT NULL,
  PRIMARY KEY (account_id, key)
) STRICT, WITHOUT ROWID;
CREATE INDEX made_preset ON made (preset_id);
CREATE INDEX made_at ON made (at);

-- What happened to accounts and presets: numbers and names of actions only, no
-- text, no address, no token. Kept for 180 days.
CREATE TABLE audit (
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,
  actor_id INTEGER,
  action TEXT NOT NULL,
  preset_id INTEGER,
  detail TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX audit_at ON audit (at);
CREATE INDEX audit_preset ON audit (preset_id);

-- People who signed in and never picked a name; they are forgotten in time.
CREATE INDEX accounts_nameless ON accounts (created_at) WHERE handle IS NULL AND banned_at IS NULL;
