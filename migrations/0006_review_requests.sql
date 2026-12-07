-- True when a reviewer request or a bot mention queued the review. Such reviews also run on drafts.
ALTER TABLE reviews
    ADD COLUMN requested BOOLEAN NOT NULL DEFAULT FALSE;
