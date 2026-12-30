DO $$
DECLARE
    hit bigint;
BEGIN
    SELECT event_id INTO STRICT hit FROM market.antivirus_events
    WHERE source='catalog' AND verdict='found' ORDER BY event_id DESC LIMIT 1;
    BEGIN
        PERFORM market.review_false_positive(hit, 'same revision must fail');
        RAISE EXCEPTION 'accepted stale evidence';
    EXCEPTION WHEN no_data_found THEN NULL;
    END;
    INSERT INTO market.antivirus_events(version_id,sha256,source,verdict,engine_database)
    SELECT version_id,sha256,'catalog','clean','ClamAV 1.4.0/12346/test'
    FROM market.antivirus_events WHERE event_id=hit;
    PERFORM market.review_false_positive(hit, 'verified test false positive');
    UPDATE market.antivirus_events SET checked_at=now()-interval '91 days';
    IF market.prune_antivirus_history() < 1 OR NOT EXISTS
        (SELECT FROM market.antivirus_reviews WHERE detection=hit)
    THEN RAISE EXCEPTION 'retention failure'; END IF;
END;
$$;
DROP FUNCTION market.review_false_positive(bigint,text);
DROP FUNCTION market.prune_antivirus_history();
DROP TABLE market.antivirus_reviews;
DELETE FROM _sqlx_migrations WHERE version=6;
