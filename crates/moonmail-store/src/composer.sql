-- Composer modes: opt-in Markdown with an HTML alternative, and Redirect,
-- which resends an archived message's verified MIME with Resent-* headers.
ALTER TABLE drafts ADD COLUMN markdown INTEGER NOT NULL DEFAULT 0;
ALTER TABLE drafts ADD COLUMN redirect_json TEXT;
