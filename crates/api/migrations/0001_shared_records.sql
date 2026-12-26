-- Everything one copy of the server used to keep in its memory or on its disk, as shared records.
-- The older tables (starter_accounts_state, starter_world_state, starter_state) stay untouched.
--
-- Times that people see are TEXT: exactly what the API serves, RFC 3339 with up to nine digits.
-- A Postgres time keeps six, so a published starter would no longer be the same.
-- Large contents live in the files bucket, named by the SHA-256 of their bytes; see objects.rs.
-- "sealed" and "value" are encrypted with STARTER_AUTH_ENCRYPTION_KEY; see seal.rs.

-- Published starters.
CREATE TABLE starters (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    owner TEXT NOT NULL,
    owner_uuid TEXT NOT NULL,
    visibility TEXT NOT NULL CHECK (visibility IN ('public', 'private')),
    version TEXT NOT NULL,
    downloads BIGINT NOT NULL CHECK (downloads >= 0),
    stars BIGINT NOT NULL CHECK (stars >= 0),
    updated_at TEXT NOT NULL,
    tags JSONB NOT NULL,
    yaml TEXT NOT NULL
);
CREATE INDEX starters_owner ON starters (owner_uuid);

-- The four tables below name a starter without a foreign key: old records may name one that is gone,
-- and they are kept too.
CREATE TABLE starter_aliases (
    alias TEXT PRIMARY KEY,
    starter_id TEXT NOT NULL
);
CREATE INDEX starter_aliases_target ON starter_aliases (starter_id);

-- The Git bundle that was pushed last. An old record may have only one of the two halves.
CREATE TABLE starter_bundles (
    starter_id TEXT PRIMARY KEY,
    commit_id TEXT,
    sha256 TEXT,
    size BIGINT,
    CHECK ((sha256 IS NULL) = (size IS NULL))
);

-- "position" keeps the order in which records were added.
CREATE TABLE starter_versions (
    position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    starter_id TEXT NOT NULL,
    version TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    notes TEXT NOT NULL,
    published_at TEXT NOT NULL
);
CREATE INDEX starter_versions_starter ON starter_versions (starter_id, position);

CREATE TABLE discussions (
    position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    starter_id TEXT NOT NULL,
    id TEXT NOT NULL,
    parent_id TEXT,
    author TEXT NOT NULL,
    author_uuid TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX discussions_starter ON discussions (starter_id, position);
CREATE INDEX discussions_author ON discussions (author_uuid);

-- Published blocks: genes, ISIs and functions.
CREATE TABLE blocks (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    owner TEXT NOT NULL,
    owner_uuid TEXT NOT NULL,
    visibility TEXT NOT NULL CHECK (visibility IN ('public', 'private')),
    version TEXT NOT NULL,
    downloads BIGINT NOT NULL CHECK (downloads >= 0),
    updated_at TEXT NOT NULL
);
CREATE INDEX blocks_owner ON blocks (owner_uuid);

CREATE TABLE block_versions (
    position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    block_id TEXT NOT NULL,
    version TEXT NOT NULL,
    published_at TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    size BIGINT NOT NULL,
    search_text TEXT NOT NULL,
    embedding REAL[],
    briefcase_entry UUID
);
CREATE INDEX block_versions_block ON block_versions (block_id, position);

-- Where a release lies in Briefcase. The key is "<starter id>:<commit>".
CREATE TABLE briefcase_entries (
    key TEXT PRIMARY KEY,
    entry UUID NOT NULL
);

-- Messages from Silicon Accounts that were already handled, and the newest profile change per account.
CREATE TABLE account_events (
    event_id TEXT PRIMARY KEY,
    seen_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX account_events_seen ON account_events (seen_at);
CREATE TABLE account_profiles (
    account_uuid TEXT PRIMARY KEY,
    updated_at TEXT NOT NULL
);

-- Sign-ins. Keys are hashes, never the secret itself; expires_at is in Unix seconds.
CREATE TABLE auth_sessions (
    key TEXT PRIMARY KEY,
    group_key TEXT,
    expires_at BIGINT NOT NULL,
    -- One copy renews a session at a time: it sets both before it asks Accounts, and clears them after.
    refresh_started BOOLEAN NOT NULL DEFAULT false,
    refresh_until BIGINT NOT NULL DEFAULT 0,
    sealed BYTEA NOT NULL
);
CREATE INDEX auth_sessions_group ON auth_sessions (group_key);
CREATE INDEX auth_sessions_expiry ON auth_sessions (expires_at);
CREATE TABLE auth_groups (
    key TEXT PRIMARY KEY,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE TABLE auth_logins (
    key TEXT PRIMARY KEY,
    expires_at BIGINT NOT NULL,
    sealed BYTEA NOT NULL
);
CREATE INDEX auth_logins_expiry ON auth_logins (expires_at);
CREATE TABLE auth_states (
    key TEXT PRIMARY KEY,
    expires_at BIGINT NOT NULL,
    sealed BYTEA NOT NULL
);
CREATE INDEX auth_states_expiry ON auth_states (expires_at);
CREATE TABLE auth_attempts (
    binding TEXT PRIMARY KEY,
    login_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- Permission for one large upload straight from the browser.
CREATE TABLE auth_uploads (
    key TEXT PRIMARY KEY,
    expires_at BIGINT NOT NULL,
    sealed BYTEA NOT NULL
);
CREATE INDEX auth_uploads_expiry ON auth_uploads (expires_at);

-- Progress of a publication, so that a retry continues it. Large contents go to the files bucket, sealed too.
CREATE TABLE feature_items (
    namespace TEXT NOT NULL,
    kind TEXT NOT NULL,
    id TEXT NOT NULL,
    value BYTEA,
    sha256 TEXT,
    size BIGINT,
    PRIMARY KEY (namespace, kind, id),
    CHECK ((value IS NULL) = (sha256 IS NOT NULL)),
    CHECK ((sha256 IS NULL) = (size IS NULL))
);
CREATE TABLE feature_locks (
    namespace TEXT PRIMARY KEY,
    owner UUID NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

-- One row. move-data may make these tables equal to the old data again and again, until a server
-- has started on them; from then on it only refuses.
CREATE TABLE data_move (
    id BOOLEAN PRIMARY KEY DEFAULT true CHECK (id),
    moved_at TIMESTAMPTZ,
    summary JSONB,
    served_since TIMESTAMPTZ
);
INSERT INTO data_move DEFAULT VALUES;
