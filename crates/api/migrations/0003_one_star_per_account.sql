-- Who has starred a starter, so that an account counts once. starters.stars stays the number people see:
-- it also holds the stars from before, whose accounts nobody wrote down.
CREATE TABLE starter_stars (
    starter_id TEXT NOT NULL,
    account_uuid TEXT NOT NULL,
    starred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (starter_id, account_uuid)
);
CREATE INDEX starter_stars_account ON starter_stars (account_uuid);
