-- Personal, local metadata only. The holder alone knows whether a value is waiting.
ALTER TABLE message ADD COLUMN secret_offer TEXT;
