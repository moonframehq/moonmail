-- Local, account-scoped mute state. A key is a message's RFC Message-ID, or
-- `moonmail:<id>` for a message without a usable one. Additive and idempotent,
-- so it runs on every open without a schema version of its own.
CREATE TABLE IF NOT EXISTS muted_messages (
    account TEXT NOT NULL, key TEXT NOT NULL,
    -- 'thread' when the user muted it, 'inherited' when a reply arrived.
    origin TEXT NOT NULL CHECK(origin IN ('thread','inherited')),
    PRIMARY KEY(account,key)
);
CREATE TABLE IF NOT EXISTS mute_settings (
    account TEXT PRIMARY KEY, archive INTEGER NOT NULL DEFAULT 0
);
