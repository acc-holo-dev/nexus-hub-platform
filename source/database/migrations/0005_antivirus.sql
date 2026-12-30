CREATE TABLE market.antivirus_events (
    event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    version_id uuid NOT NULL,
    sha256 bytea NOT NULL CHECK (octet_length(sha256) = 32),
    checked_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    source text NOT NULL,
    verdict text NOT NULL CHECK (verdict IN ('clean','found','error')),
    engine_database text
);
CREATE INDEX antivirus_history ON market.antivirus_events(version_id, source, checked_at DESC);
CREATE INDEX antivirus_blocks ON market.antivirus_events(sha256) WHERE verdict = 'found';
