-- Finding comments without code that a user asked to apply. The worker writes
-- the missing code into the comment and deletes the row. `run_after` is the
-- lease end while `locked_by` is set, else the next due time.
CREATE TABLE fix_requests (
    comment_id      BIGINT PRIMARY KEY,
    installation_id BIGINT NOT NULL REFERENCES installations (id) ON DELETE CASCADE,
    repo_id         BIGINT NOT NULL,
    repo_full_name  TEXT NOT NULL,
    pr_number       INTEGER NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    locked_by       TEXT,
    run_after       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX fix_requests_queue_idx ON fix_requests (run_after);
