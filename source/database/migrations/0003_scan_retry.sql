ALTER TABLE market.versions
    ADD COLUMN scan_failures integer NOT NULL DEFAULT 0 CHECK (scan_failures >= 0),
    ADD COLUMN scan_retry_at timestamptz;

CREATE INDEX versions_scan_due ON market.versions (scan_retry_at, created_at, id)
    WHERE state = 'quarantine';
