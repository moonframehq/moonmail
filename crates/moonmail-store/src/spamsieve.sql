CREATE TABLE IF NOT EXISTS spamsieve_settings (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    enabled INTEGER NOT NULL, train INTEGER NOT NULL, good_below INTEGER NOT NULL, mailbox INTEGER
);
INSERT OR IGNORE INTO spamsieve_settings VALUES (1,0,1,0,NULL);
CREATE TABLE IF NOT EXISTS spamsieve_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message INTEGER NOT NULL UNIQUE REFERENCES messages(id) ON DELETE CASCADE,
    folder INTEGER, training INTEGER, manual INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS spamsieve_scores (
    message INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, score INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS spamsieve_smart_scope (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    search_id INTEGER NOT NULL REFERENCES saved_searches(id)
);
CREATE TABLE IF NOT EXISTS junk_report_folders (
    account TEXT PRIMARY KEY, mailbox INTEGER NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS junk_filing_keywords (
    operation INTEGER PRIMARY KEY REFERENCES keyword_operations(id) ON DELETE CASCADE
);
