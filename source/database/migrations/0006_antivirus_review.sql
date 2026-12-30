CREATE TABLE market.antivirus_reviews (
    detection bigint PRIMARY KEY REFERENCES market.antivirus_events(event_id),
    evidence bigint NOT NULL REFERENCES market.antivirus_events(event_id),
    reviewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    reviewer text NOT NULL DEFAULT session_user,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 10 AND 500)
);

CREATE FUNCTION market.review_false_positive(target bigint, explanation text)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    proof bigint;
BEGIN
    SELECT c.event_id INTO STRICT proof
    FROM market.antivirus_events d
    JOIN market.antivirus_events c ON c.sha256 = d.sha256 AND c.version_id = d.version_id
    WHERE d.event_id = target AND d.verdict = 'found'
      AND c.verdict = 'clean' AND c.checked_at > d.checked_at
      AND c.checked_at BETWEEN now() - interval '1 hour' AND clock_timestamp()
      AND split_part(c.engine_database, '/', 2)::bigint > split_part(d.engine_database, '/', 2)::bigint
    ORDER BY c.checked_at DESC LIMIT 1 FOR SHARE OF c, d;
    INSERT INTO market.antivirus_reviews(detection, evidence, reason)
    VALUES (target, proof, explanation);
END;
$$;
REVOKE EXECUTE ON FUNCTION market.review_false_positive(bigint, text) FROM PUBLIC;

CREATE INDEX antivirus_retention ON market.antivirus_events(checked_at)
    WHERE verdict IN ('clean', 'error');
CREATE INDEX antivirus_evidence ON market.antivirus_reviews(evidence);

CREATE FUNCTION market.prune_antivirus_history()
RETURNS bigint LANGUAGE sql AS $$
    WITH expired AS (
        SELECT event_id FROM market.antivirus_events e
        WHERE verdict IN ('clean', 'error') AND checked_at < now() - interval '90 days'
          AND NOT EXISTS (SELECT FROM market.antivirus_reviews WHERE evidence=e.event_id)
        ORDER BY checked_at LIMIT 1000 FOR UPDATE SKIP LOCKED
    ), removed AS (
        DELETE FROM market.antivirus_events WHERE event_id IN (SELECT event_id FROM expired)
        RETURNING event_id
    )
    SELECT count(*) FROM removed;
$$;
REVOKE EXECUTE ON FUNCTION market.prune_antivirus_history() FROM PUBLIC;
