CREATE SCHEMA people;

CREATE TABLE people.accounts (
    id uuid PRIMARY KEY,
    public_id uuid NOT NULL UNIQUE,
    email_norm text NOT NULL UNIQUE CHECK (length(email_norm) BETWEEN 3 AND 254),
    email_delivery text NOT NULL,
    password_phc text NOT NULL,
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'active')),
    email_verified_at timestamptz,
    auth_epoch bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((status = 'active') = (email_verified_at IS NOT NULL))
);

CREATE TABLE people.usernames (
    key text PRIMARY KEY CHECK (key ~ '^[a-z0-9_]{3,24}$'),
    account_id uuid NOT NULL REFERENCES people.accounts(id),
    kind text NOT NULL DEFAULT 'current' CHECK (kind IN ('current', 'alias', 'reserved')),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX usernames_one_current
    ON people.usernames (account_id) WHERE kind = 'current';

CREATE TABLE people.profiles (
    account_id uuid PRIMARY KEY REFERENCES people.accounts(id),
    display_name text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 60),
    bio_document jsonb NOT NULL DEFAULT '""'::jsonb,
    show_bio boolean NOT NULL DEFAULT false,
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (jsonb_typeof(bio_document) = 'string'),
    CHECK (char_length(bio_document #>> '{}') <= 1000)
);

CREATE TABLE people.challenges (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES people.accounts(id),
    purpose text NOT NULL CHECK (purpose = 'email_verify'),
    digest bytea NOT NULL UNIQUE CHECK (octet_length(digest) = 32),
    expires_at timestamptz NOT NULL,
    used_at timestamptz
);

CREATE INDEX challenges_pending_account
    ON people.challenges (account_id) WHERE used_at IS NULL;

CREATE TABLE people.sessions (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES people.accounts(id),
    subject_hash bytea NOT NULL UNIQUE CHECK (octet_length(subject_hash) = 32),
    kind text NOT NULL DEFAULT 'web' CHECK (kind = 'web'),
    auth_epoch bigint NOT NULL,
    issued_at timestamptz NOT NULL DEFAULT now(),
    idle_until timestamptz NOT NULL,
    absolute_until timestamptz NOT NULL,
    revoked_at timestamptz,
    CHECK (idle_until <= absolute_until)
);

CREATE INDEX sessions_active_account
    ON people.sessions (account_id, issued_at DESC) WHERE revoked_at IS NULL;
