-- Original deliveries have no update. The host keeps the previous
-- delivery identity and the conversation position, never the old text.
ALTER TABLE delivery ADD COLUMN message_update TEXT;
