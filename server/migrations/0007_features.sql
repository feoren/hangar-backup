-- What an agent said it can do with its last poll, separated by commas (`FEATURE_*` of the
-- protocol crate). Offered to the admin only when the device that writes the files has it.
ALTER TABLE devices ADD COLUMN features TEXT NOT NULL DEFAULT '';
