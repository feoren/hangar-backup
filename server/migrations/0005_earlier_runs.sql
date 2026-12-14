-- What a run builds upon: the snapshot it compares with, and the run that broke off before it. The
-- device may read the file lists of both as long as it runs.
ALTER TABLE runs ADD COLUMN baseline INTEGER REFERENCES runs (id) ON DELETE SET NULL;
ALTER TABLE runs ADD COLUMN resumes INTEGER REFERENCES runs (id) ON DELETE SET NULL;
-- The run an order began with, when this one is another try after a break.
ALTER TABLE runs ADD COLUMN first_try INTEGER;
-- For deleting a job: every run that goes is looked for in both.
CREATE INDEX runs_by_baseline ON runs (baseline) WHERE baseline IS NOT NULL;
CREATE INDEX runs_by_resumes ON runs (resumes) WHERE resumes IS NOT NULL;
