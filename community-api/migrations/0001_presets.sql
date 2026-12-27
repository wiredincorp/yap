-- Community presets. Times are milliseconds since 1970. IDs are random, so
-- they tell nothing about how many there are.

CREATE TABLE accounts (
  id INTEGER PRIMARY KEY,
  -- Who it is at WorkOS: "user_" and random letters. Never an email.
  workos_user TEXT NOT NULL UNIQUE,
  handle TEXT UNIQUE,
  role TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('user', 'moderator')),
  banned_at INTEGER,
  created_at INTEGER NOT NULL
) STRICT;

-- Names of people who left: nobody else can become them.
CREATE TABLE retired_handles (
  handle TEXT PRIMARY KEY,
  at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Plugins the service vouches for: their name and maker win over what a
-- creator says.
CREATE TABLE plugins (
  class_id TEXT PRIMARY KEY CHECK (length(class_id) = 32 AND class_id = upper(class_id)),
  name TEXT NOT NULL,
  vendor TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE presets (
  id INTEGER PRIMARY KEY,
  owner_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  -- The owner's handle, which never changes, so a list needs no join.
  creator TEXT NOT NULL,
  title TEXT NOT NULL,
  title_key TEXT NOT NULL,
  about TEXT NOT NULL,
  license TEXT NOT NULL CHECK (license IN ('CC0-1.0', 'CC-BY-4.0')),
  tags TEXT NOT NULL CHECK (json_valid(tags)),
  effects TEXT NOT NULL CHECK (json_valid(effects)),
  tone TEXT NOT NULL CHECK (json_valid(tone)),
  plugin_count INTEGER NOT NULL,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'live', 'held', 'removed')),
  note TEXT NOT NULL DEFAULT '',
  -- Its text has to be looked at before others see it.
  odd INTEGER NOT NULL CHECK (odd IN (0, 1)),
  adds INTEGER NOT NULL DEFAULT 0,
  revision INTEGER NOT NULL DEFAULT 1,
  fingerprint TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
) STRICT;

-- One index for each order a list can have, of only what lists show.
CREATE INDEX live_popular ON presets (adds DESC, id DESC) WHERE status = 'live';
CREATE INDEX live_new ON presets (updated_at DESC, id DESC) WHERE status = 'live';
CREATE INDEX live_name ON presets (title_key, id) WHERE status = 'live';
CREATE INDEX live_creator ON presets (creator) WHERE status = 'live';
CREATE INDEX presets_owner ON presets (owner_id, updated_at DESC);
CREATE INDEX presets_held ON presets (updated_at) WHERE status = 'held';
-- The same chain is in the list once, whoever is quicker.
CREATE UNIQUE INDEX live_once ON presets (fingerprint) WHERE status = 'live';

-- The checked package itself, apart from what lists read.
CREATE TABLE packages (
  preset_id INTEGER PRIMARY KEY REFERENCES presets (id) ON DELETE CASCADE,
  package TEXT NOT NULL CHECK (json_valid(package) AND length(package) <= 65536)
) STRICT;

CREATE TABLE preset_tags (
  tag TEXT NOT NULL,
  preset_id INTEGER NOT NULL REFERENCES presets (id) ON DELETE CASCADE,
  PRIMARY KEY (tag, preset_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX preset_tags_preset ON preset_tags (preset_id);

CREATE TABLE preset_plugins (
  preset_id INTEGER NOT NULL REFERENCES presets (id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  class_id TEXT NOT NULL,
  name TEXT NOT NULL,
  vendor TEXT NOT NULL,
  version TEXT NOT NULL,
  PRIMARY KEY (preset_id, position)
) STRICT, WITHOUT ROWID;

-- What a search looks through; rowid is the preset's ID. "words" has the title
-- too, so that one word can be in the title and another in the rest.
CREATE VIRTUAL TABLE preset_search USING fts5 (title, words, tokenize = 'unicode61 remove_diacritics 0', prefix = '2 3');
CREATE TRIGGER presets_forget_search AFTER DELETE ON presets BEGIN
  DELETE FROM preset_search WHERE rowid = old.id;
END;

-- Who added a preset: each person counts once.
CREATE TABLE adds (
  preset_id INTEGER NOT NULL REFERENCES presets (id) ON DELETE CASCADE,
  account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  PRIMARY KEY (preset_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX adds_account ON adds (account_id);
CREATE TRIGGER adds_count AFTER INSERT ON adds BEGIN
  UPDATE presets SET adds = adds + 1 WHERE id = new.preset_id;
END;

CREATE TABLE reports (
  preset_id INTEGER NOT NULL REFERENCES presets (id) ON DELETE CASCADE,
  account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
  reason TEXT NOT NULL CHECK (reason IN ('stolen', 'offensive', 'loud', 'spam', 'other')),
  at INTEGER NOT NULL,
  PRIMARY KEY (preset_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX reports_account ON reports (account_id);
