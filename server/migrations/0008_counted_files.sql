-- The files on each page as the server counted them. Retention goes by these and never by what a
-- device says in its stats: a device that was taken over could otherwise claim any number and make
-- its empty snapshots push out the good ones. NULL for pages from before this column and for those
-- taken in from a manifest; the server counts them before the retention of their job goes on.
ALTER TABLE run_pages ADD COLUMN files INTEGER CHECK (files IS NULL OR files >= 0);

-- Retention looks for pages without a count on every round and fills them in by object; this keeps
-- that from reading the whole table once every page is counted.
CREATE INDEX run_pages_uncounted ON run_pages (object) WHERE files IS NULL;
