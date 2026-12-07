-- NULL: not inspected yet (archived before v32 or unparseable). The reader
-- fills it when a message is opened; navigation never reads bodies for it.
ALTER TABLE messages ADD COLUMN attachments INTEGER;
