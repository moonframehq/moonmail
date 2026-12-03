-- What a read-only account would have sent to its server. One row per queued
-- change, refreshed while it stays queued. A debugging log: nothing here is
-- authoritative, and the queues themselves still decide what is sent.
CREATE TABLE IF NOT EXISTS dry_run (
    id INTEGER PRIMARY KEY, account TEXT NOT NULL, key TEXT NOT NULL,
    kind TEXT NOT NULL, action TEXT NOT NULL, command TEXT NOT NULL,
    target TEXT NOT NULL DEFAULT '',
    first_at INTEGER NOT NULL, last_at INTEGER NOT NULL,
    UNIQUE(account, key)
);
CREATE INDEX IF NOT EXISTS dry_run_recent ON dry_run(last_at DESC, id DESC);
PRAGMA user_version=38;
