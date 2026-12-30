CREATE SCHEMA market;
CREATE SCHEMA IF NOT EXISTS ops;

CREATE TABLE market.products (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES people.accounts(id),
    game text NOT NULL DEFAULT 'mta' CHECK (game = 'mta'),
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 100),
    description text NOT NULL CHECK (char_length(description) <= 2000),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX products_owner_created ON market.products (owner_id, created_at DESC, id);

CREATE TABLE market.versions (
    id uuid PRIMARY KEY,
    product_id uuid NOT NULL REFERENCES market.products(id),
    state text NOT NULL DEFAULT 'quarantine'
        CHECK (state IN ('quarantine', 'pending_review', 'rejected', 'published', 'revoked')),
    size_bytes bigint NOT NULL CHECK (size_bytes BETWEEN 1 AND 16777216),
    sha256 bytea NOT NULL CHECK (octet_length(sha256) = 32),
    reason text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now(),
    published_at timestamptz,
    CHECK (state <> 'published' OR published_at IS NOT NULL)
);

CREATE UNIQUE INDEX one_published_version ON market.versions (product_id)
    WHERE state = 'published';

CREATE UNIQUE INDEX one_pending_version ON market.versions (product_id)
    WHERE state IN ('quarantine', 'pending_review');

CREATE INDEX versions_resource ON market.versions (product_id, created_at DESC, id);
CREATE INDEX versions_quarantine ON market.versions (created_at, id) WHERE state = 'quarantine';
CREATE INDEX versions_catalog ON market.versions (published_at DESC, id) WHERE state = 'published';

CREATE TABLE ops.publication_moderators (
    account_id uuid PRIMARY KEY REFERENCES people.accounts(id),
    granted_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE market.publication_events (
    id uuid PRIMARY KEY,
    version_id uuid NOT NULL REFERENCES market.versions(id),
    actor_id uuid NOT NULL REFERENCES people.accounts(id),
    action text NOT NULL CHECK (action IN ('approved', 'rejected', 'revoked', 'replaced')),
    reason text NOT NULL,
    happened_at timestamptz NOT NULL DEFAULT now()
);
