-- What moderators need to decide fairly, and to notice who keeps breaking the rules.

-- How many of someone's presets were taken down. Deleting them changes nothing.
ALTER TABLE accounts ADD COLUMN strikes INTEGER NOT NULL DEFAULT 0;

-- When a moderator dealt with a report. It stays for a while, so that the same
-- people can't hide what was found to be fine.
ALTER TABLE reports ADD COLUMN heard_at INTEGER;
CREATE INDEX reports_open ON reports (at, preset_id) WHERE heard_at IS NULL;
CREATE INDEX reports_heard ON reports (heard_at) WHERE heard_at IS NOT NULL;
