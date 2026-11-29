-- One mailing list per message, from its List-Id header (RFC 2919). Navigation
-- groups by list_id without reading bodies or raw blobs.
CREATE TABLE IF NOT EXISTS message_lists (
    message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    list_id TEXT NOT NULL,
    name TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS message_lists_list ON message_lists(list_id, message_id);
-- Messages stored before List-Id indexing are read once, in bounded batches,
-- from their immutable blobs: ids in (cursor, upper] remain to be read.
CREATE TABLE IF NOT EXISTS list_backfill (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    cursor INTEGER NOT NULL,
    upper INTEGER NOT NULL
);
INSERT OR IGNORE INTO list_backfill VALUES (1, 0, COALESCE((SELECT MAX(id) FROM messages), 0));
PRAGMA user_version=33;
