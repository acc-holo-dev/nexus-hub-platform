-- Единственная схема NEXUS HUB. Один атомарный блок также при запуске через psql.
-- Параллельные старты сериализуются в пределах одной базы. Повторный запуск
-- только проверяет контракт. Утраченную таблицу нельзя принять за пустую.
DO $nexus$
BEGIN
    SET LOCAL lock_timeout = '10s';
    PERFORM pg_advisory_xact_lock(761028, 1);

    IF to_regclass('public._sqlx_migrations') IS NOT NULL THEN
        -- Сохранённая история прежней версии остаётся доступной только для сверки.
        IF NOT (SELECT count(*) = 6 AND count(DISTINCT version) = 6
                       AND bool_and(success AND version BETWEEN 1 AND 6)
                FROM public._sqlx_migrations) THEN
            RAISE EXCEPTION 'incompatible previous installation' USING ERRCODE = 'NH001';
        END IF;
    ELSIF to_regnamespace('people') IS NULL AND to_regnamespace('market') IS NULL
          AND to_regnamespace('ops') IS NULL THEN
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

        CREATE SCHEMA market;
        CREATE SCHEMA ops;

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
            scan_failures integer NOT NULL DEFAULT 0 CHECK (scan_failures >= 0),
            scan_retry_at timestamptz,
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

        CREATE INDEX versions_scan_due ON market.versions (scan_retry_at, created_at, id)
            WHERE state = 'quarantine';

        CREATE TABLE ops.storage_limits (
            singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
            max_total_bytes bigint NOT NULL CHECK (max_total_bytes > 0),
            max_total_files bigint NOT NULL CHECK (max_total_files > 0),
            max_owner_bytes bigint NOT NULL CHECK (max_owner_bytes > 0),
            max_owner_files bigint NOT NULL CHECK (max_owner_files > 0)
        );

        INSERT INTO ops.storage_limits (singleton, max_total_bytes, max_total_files, max_owner_bytes, max_owner_files)
        VALUES (true, 2147483648, 4096, 134217728, 128);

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
    END IF;

    -- Все версии до появления режима выдачи были бесплатными. Новые записи обязаны выбрать режим явно.
    IF NOT EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'market.versions'::regclass
                   AND attname = 'delivery' AND NOT attisdropped) THEN
        IF EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'market.versions'::regclass
                   AND (attisdropped OR attnum > 10)) THEN
            RAISE EXCEPTION 'missing delivery mode' USING ERRCODE = 'NH002';
        END IF;
        ALTER TABLE market.versions ADD COLUMN delivery text NOT NULL DEFAULT 'free'
            CONSTRAINT versions_delivery CHECK (delivery IN ('free','entitled'));
        ALTER TABLE market.versions ALTER COLUMN delivery DROP DEFAULT;
        -- Предыдущая сборка знает только state. До приёмки прав нельзя открыть ей платный ZIP.
        ALTER TABLE market.versions ADD CONSTRAINT publication_free_only
            CHECK (state <> 'published' OR delivery = 'free');
    END IF;
    IF NOT EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'market.versions'::regclass
                   AND attname = 'delivery' AND atttypid = 'text'::regtype
                   AND attnotnull AND NOT atthasdef AND NOT attisdropped)
       OR NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid = 'market.versions'::regclass
                      AND conname = 'versions_delivery' AND convalidated)
       OR NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid = 'market.versions'::regclass
                      AND conname = 'publication_free_only' AND convalidated) THEN
        RAISE EXCEPTION 'incompatible market.versions.delivery' USING ERRCODE = 'NH002';
    END IF;

    -- Проверка обязательных полей без чтения пользовательских строк.
    PERFORM id, public_id, email_norm, email_delivery, password_phc, status,
            email_verified_at, auth_epoch, created_at, updated_at FROM people.accounts LIMIT 0;
    PERFORM key, account_id, kind, created_at FROM people.usernames LIMIT 0;
    PERFORM account_id, display_name, bio_document, show_bio, version, updated_at FROM people.profiles LIMIT 0;
    PERFORM id, account_id, purpose, digest, expires_at, used_at FROM people.challenges LIMIT 0;
    PERFORM id, account_id, subject_hash, kind, auth_epoch, issued_at, idle_until,
            absolute_until, revoked_at FROM people.sessions LIMIT 0;
    PERFORM id, owner_id, game, title, description, created_at FROM market.products LIMIT 0;
    PERFORM id, product_id, state, size_bytes, sha256, reason, created_at, published_at,
            scan_failures, scan_retry_at FROM market.versions LIMIT 0;
    PERFORM account_id, granted_at FROM ops.publication_moderators LIMIT 0;
    PERFORM id, version_id, actor_id, action, reason, happened_at FROM market.publication_events LIMIT 0;
    PERFORM event_id, version_id, sha256, checked_at, source, verdict, engine_database
            FROM market.antivirus_events LIMIT 0;
    PERFORM detection, evidence, reviewed_at, reviewer, reason FROM market.antivirus_reviews LIMIT 0;

    IF NOT EXISTS (SELECT FROM ops.storage_limits WHERE singleton AND max_total_bytes > 0
                   AND max_owner_bytes > 0 AND max_total_files > 0 AND max_owner_files > 0)
       OR to_regprocedure('market.review_false_positive(bigint,text)') IS NULL
       OR to_regprocedure('market.prune_antivirus_history()') IS NULL
       OR (SELECT count(*) FROM pg_index WHERE indisvalid AND indisunique
           AND indexrelid IN ('people.usernames_one_current'::regclass,
                              'market.one_published_version'::regclass,
                              'market.one_pending_version'::regclass)) <> 3 THEN
        RAISE EXCEPTION 'incomplete database contract' USING ERRCODE = 'NH002';
    END IF;
END
$nexus$;
