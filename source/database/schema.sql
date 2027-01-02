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

    -- #27. Только синтетические рублёвые операции. Повторный запуск проверяет уже созданную схему.
    IF to_regnamespace('money') IS NULL THEN
        CREATE SCHEMA money;
        CREATE TABLE money.accounts (
            id uuid PRIMARY KEY,
            owner_kind text NOT NULL CHECK (owner_kind IN ('platform','seller','provider')),
            owner_id uuid NOT NULL,
            currency char(3) NOT NULL CHECK (currency = 'RUB'),
            bucket text NOT NULL,
            origin text NOT NULL CHECK (origin = 'mock'),
            normal_side text NOT NULL CHECK (normal_side IN ('debit','credit')),
            allow_negative boolean NOT NULL DEFAULT false CHECK (NOT allow_negative),
            UNIQUE(owner_kind,owner_id,currency,bucket,origin),
            UNIQUE(id,currency),
            CHECK ((owner_kind,bucket,normal_side) IN (
                ('provider','settlement','debit'), ('seller','hold','credit'),
                ('seller','available','credit'), ('platform','commission','credit'),
                ('platform','acquiring','debit')
            ))
        );
        CREATE TABLE money.journal (
            id uuid PRIMARY KEY,
            currency char(3) NOT NULL CHECK (currency = 'RUB'),
            effect_kind text NOT NULL CHECK (effect_kind IN ('mock_sale','mock_fee','mock_reversal')),
            effect_key text NOT NULL CHECK (char_length(btrim(effect_key)) BETWEEN 1 AND 200),
            length integer NOT NULL CHECK (length BETWEEN 2 AND 128),
            recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
            reversal_of uuid REFERENCES money.journal(id),
            actor_id uuid,
            reason text,
            UNIQUE(effect_kind,effect_key),
            UNIQUE(id,currency),
            CHECK ((effect_kind = 'mock_reversal' AND reversal_of IS NOT NULL AND reversal_of <> id
                    AND actor_id IS NOT NULL AND reason IS NOT NULL AND char_length(btrim(reason)) BETWEEN 1 AND 500)
                OR (effect_kind <> 'mock_reversal' AND reversal_of IS NULL AND actor_id IS NULL AND reason IS NULL))
        );
        CREATE INDEX money_recorded ON money.journal(recorded_at,id);
        CREATE INDEX money_reversed ON money.journal(reversal_of) WHERE reversal_of IS NOT NULL;
        CREATE TABLE money.postings (
            journal_id uuid NOT NULL,
            seq integer NOT NULL CHECK (seq > 0),
            account_id uuid NOT NULL,
            currency char(3) NOT NULL,
            side text NOT NULL CHECK (side IN ('debit','credit')),
            amount_minor bigint NOT NULL CHECK (amount_minor > 0),
            PRIMARY KEY(journal_id,seq),
            UNIQUE(journal_id,account_id),
            FOREIGN KEY(journal_id,currency) REFERENCES money.journal(id,currency),
            FOREIGN KEY(account_id,currency) REFERENCES money.accounts(id,currency)
        );
        CREATE INDEX money_account_entries ON money.postings(account_id,journal_id,seq);
        CREATE TABLE money.balance_snapshots (
            account_id uuid PRIMARY KEY REFERENCES money.accounts(id),
            revision bigint NOT NULL CHECK (revision > 0),
            amount_minor bigint NOT NULL CHECK (amount_minor >= 0),
            last_journal_id uuid NOT NULL REFERENCES money.journal(id),
            updated_at timestamptz NOT NULL DEFAULT clock_timestamp()
        );

        CREATE FUNCTION money.reject_change() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            RAISE EXCEPTION 'immutable ledger history' USING ERRCODE = 'NH101';
        END $$;
        CREATE TRIGGER keep_accounts BEFORE UPDATE OR DELETE OR TRUNCATE ON money.accounts
            FOR EACH STATEMENT EXECUTE FUNCTION money.reject_change();
        CREATE TRIGGER keep_journal BEFORE UPDATE OR DELETE OR TRUNCATE ON money.journal
            FOR EACH STATEMENT EXECUTE FUNCTION money.reject_change();
        CREATE TRIGGER keep_postings BEFORE UPDATE OR DELETE OR TRUNCATE ON money.postings
            FOR EACH STATEMENT EXECUTE FUNCTION money.reject_change();
        CREATE TRIGGER protect_balances BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE ON money.balance_snapshots
            FOR EACH STATEMENT WHEN (pg_trigger_depth() = 0) EXECUTE FUNCTION money.reject_change();

        -- Все позиции 1..length должны быть заняты к COMMIT. Поздняя вставка невозможна по PK.
        CREATE FUNCTION money.check_slot() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF NOT EXISTS (SELECT FROM money.journal WHERE id = NEW.journal_id AND NEW.seq <= length) THEN
                RAISE EXCEPTION 'invalid posting position' USING ERRCODE = 'NH102';
            END IF;
            RETURN NEW;
        END $$;
        CREATE TRIGGER check_slot BEFORE INSERT ON money.postings
            FOR EACH ROW EXECUTE FUNCTION money.check_slot();

        CREATE FUNCTION money.post_journal() RETURNS trigger LANGUAGE plpgsql AS $$
        DECLARE
            line record;
            prior bigint;
        BEGIN
            IF (SELECT count(*) = NEW.length
                       AND sum(amount_minor) FILTER (WHERE side='debit') BETWEEN 1 AND 9223372036854775807
                       AND sum(amount_minor) FILTER (WHERE side='credit') = sum(amount_minor) FILTER (WHERE side='debit')
                    FROM money.postings WHERE journal_id = NEW.id) IS NOT TRUE THEN
                RAISE EXCEPTION 'incomplete or unbalanced journal' USING ERRCODE = 'NH103';
            END IF;

            -- Сбалансированная сумма сама по себе не разрешает перевод между любыми счетами.
            IF NEW.effect_kind IN ('mock_sale','mock_fee') AND EXISTS (
                SELECT FROM money.postings p JOIN money.accounts a ON a.id = p.account_id
                WHERE p.journal_id = NEW.id AND NOT (
                    (NEW.effect_kind = 'mock_sale' AND (a.bucket, p.side) IN (
                        ('settlement','debit'), ('hold','credit'), ('commission','credit')))
                    OR (NEW.effect_kind = 'mock_fee' AND (a.bucket, p.side) IN (
                        ('acquiring','debit'), ('settlement','credit')))
                )
            ) THEN
                RAISE EXCEPTION 'forbidden mock movement' USING ERRCODE = 'NH105';
            END IF;
            IF NEW.reversal_of IS NOT NULL THEN
                -- Сначала сериализуем компенсации оригинала, затем читаем уже зафиксированные доли.
                PERFORM id FROM money.journal WHERE id = NEW.reversal_of AND reversal_of IS NULL FOR NO KEY UPDATE;
                IF NOT FOUND OR EXISTS (
                    SELECT FROM money.journal j JOIN money.postings p ON p.journal_id = j.id
                    LEFT JOIN money.postings original
                      ON original.journal_id = NEW.reversal_of AND original.account_id = p.account_id
                    WHERE j.reversal_of = NEW.reversal_of
                    GROUP BY p.account_id, original.amount_minor, original.side
                    HAVING original.amount_minor IS NULL OR bool_or(p.side = original.side)
                        OR sum(p.amount_minor) > original.amount_minor
                ) THEN
                    RAISE EXCEPTION 'invalid reversal' USING ERRCODE = 'NH104';
                END IF;
            END IF;

            -- Строка счёта существует и при первом движении. Порядок един для всех эффектов.
            FOR line IN
                SELECT a.id, CASE WHEN p.side = a.normal_side THEN p.amount_minor ELSE -p.amount_minor END AS delta
                FROM money.postings p JOIN money.accounts a ON a.id = p.account_id
                WHERE p.journal_id = NEW.id ORDER BY a.id FOR NO KEY UPDATE OF a
            LOOP
                SELECT amount_minor INTO prior FROM money.balance_snapshots WHERE account_id = line.id FOR UPDATE;
                IF FOUND THEN
                    UPDATE money.balance_snapshots SET amount_minor = prior + line.delta,
                        revision = revision + 1, last_journal_id = NEW.id, updated_at = clock_timestamp()
                    WHERE account_id = line.id;
                ELSE
                    INSERT INTO money.balance_snapshots(account_id, revision, amount_minor, last_journal_id)
                    VALUES(line.id, 1, line.delta, NEW.id);
                END IF;
            END LOOP;
            RETURN NULL;
        END $$;
        CREATE CONSTRAINT TRIGGER post_journal AFTER INSERT ON money.journal
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION money.post_journal();

        CREATE VIEW money.rebuilt_balances AS
            SELECT a.id AS account_id, a.currency, count(p.seq) AS revision,
                COALESCE(sum(CASE WHEN p.side = a.normal_side THEN p.amount_minor ELSE -p.amount_minor END),0)
                    AS amount_minor
            FROM money.accounts a LEFT JOIN money.postings p ON p.account_id = a.id
            GROUP BY a.id, a.currency;
    END IF;
    PERFORM id,owner_kind,owner_id,currency,bucket,origin,normal_side,allow_negative FROM money.accounts LIMIT 0;
    PERFORM id,currency,effect_kind,effect_key,length,recorded_at,reversal_of,actor_id,reason FROM money.journal LIMIT 0;
    PERFORM journal_id,seq,account_id,currency,side,amount_minor FROM money.postings LIMIT 0;
    PERFORM account_id,revision,amount_minor,last_journal_id,updated_at FROM money.balance_snapshots LIMIT 0;
    PERFORM account_id,currency,revision,amount_minor FROM money.rebuilt_balances LIMIT 0;
    IF (SELECT count(*) FROM pg_trigger WHERE tgenabled IN ('O','A') AND NOT tgisinternal
        AND ((tgrelid='money.journal'::regclass AND tgname='post_journal' AND tgdeferrable AND tginitdeferred)
          OR (tgrelid='money.journal'::regclass AND tgname='keep_journal')
          OR (tgrelid='money.accounts'::regclass AND tgname='keep_accounts')
          OR (tgrelid='money.postings'::regclass AND tgname IN ('keep_postings','check_slot'))
          OR (tgrelid='money.balance_snapshots'::regclass AND tgname='protect_balances'))) <> 6 THEN
        RAISE EXCEPTION 'incomplete mock ledger' USING ERRCODE = 'NH002';
    END IF;

    -- Старые серверы видят только published. Платная версия туда не переходит.
    IF to_regnamespace('mock') IS NULL AND to_regclass('market.orders') IS NULL
       AND to_regclass('market.one_live_version') IS NULL THEN
        ALTER TABLE market.versions DROP CONSTRAINT versions_state_check;
        ALTER TABLE market.versions ADD CONSTRAINT versions_state_check
            CHECK (state IN ('quarantine','pending_review','rejected','published','revoked','offered')),
            ADD CONSTRAINT offer_entitled CHECK (state <> 'offered' OR
                (delivery = 'entitled' AND published_at IS NOT NULL));
        CREATE UNIQUE INDEX one_live_version ON market.versions(product_id)
            WHERE state IN ('published','offered');
        CREATE TABLE market.orders (
            id uuid PRIMARY KEY,
            buyer uuid NOT NULL REFERENCES people.accounts(id),
            seller uuid NOT NULL REFERENCES people.accounts(id) CHECK (seller <> buyer),
            client_key uuid NOT NULL,
            version_id uuid NOT NULL REFERENCES market.versions(id),
            sha256 bytea NOT NULL CHECK (octet_length(sha256)=32),
            title text NOT NULL,
            license text NOT NULL,
            amount bigint NOT NULL CHECK (amount=100000),
            currency text NOT NULL CHECK (currency='RUB'),
            bps integer NOT NULL CHECK (bps BETWEEN 1 AND 9999),
            fee bigint NOT NULL CHECK (fee=bps*10),
            accepted_at timestamptz NOT NULL DEFAULT now(),
            UNIQUE(buyer,client_key)
        );
        -- Реестр имитирует отдельную систему. Нет FK или каскада от заказа.
        CREATE SCHEMA mock;
        CREATE TABLE mock.receipts (
            order_key uuid PRIMARY KEY,
            id uuid NOT NULL UNIQUE,
            amount bigint NOT NULL CHECK (amount>0),
            currency text NOT NULL CHECK (currency='RUB'),
            confirmed boolean NOT NULL,
            created_at timestamptz NOT NULL DEFAULT now()
        );
        CREATE FUNCTION market.reject_change() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            RAISE EXCEPTION 'immutable checkout data' USING ERRCODE = 'NH102';
        END $$;
        CREATE TRIGGER keep_orders BEFORE UPDATE OR DELETE OR TRUNCATE ON market.orders
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE TRIGGER keep_receipts BEFORE UPDATE OR DELETE OR TRUNCATE ON mock.receipts
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE TRIGGER keep_delivery BEFORE UPDATE OF delivery,sha256 ON market.versions
            FOR EACH ROW EXECUTE FUNCTION market.reject_change();
    END IF;
    PERFORM id,buyer,seller,client_key,version_id,sha256,title,license,amount,currency,bps,fee,accepted_at
        FROM market.orders LIMIT 0;
    PERFORM order_key,id,amount,currency,confirmed,created_at FROM mock.receipts LIMIT 0;
    IF to_regclass('market.one_live_version') IS NULL OR
       (SELECT count(*) FROM pg_trigger WHERE tgenabled IN ('O','A') AND
        ((tgrelid='market.orders'::regclass AND tgname='keep_orders') OR
         (tgrelid='mock.receipts'::regclass AND tgname='keep_receipts') OR
         (tgrelid='market.versions'::regclass AND tgname='keep_delivery'))) <> 3 THEN
        RAISE EXCEPTION 'incomplete checkout' USING ERRCODE = 'NH002';
    END IF;

    -- #29. Уведомления Mock проверяются по реестру, снимки #28 не меняются.
    IF to_regclass('mock.notifications') IS NULL AND to_regclass('market.settlements') IS NULL
       AND to_regclass('market.entitlements') IS NULL AND to_regclass('market.payment_events') IS NULL
       AND to_regclass('market.outbox') IS NULL THEN
        CREATE TABLE mock.notifications (
            id uuid PRIMARY KEY,
            receipt uuid NOT NULL REFERENCES mock.receipts(id),
            merchant text NOT NULL,
            order_id uuid NOT NULL,
            amount bigint NOT NULL,
            currency text NOT NULL,
            status text NOT NULL
        );
        CREATE TRIGGER keep_notifications BEFORE UPDATE OR DELETE OR TRUNCATE ON mock.notifications
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE TABLE market.settlements (
            order_id uuid PRIMARY KEY REFERENCES market.orders(id),
            receipt uuid UNIQUE NOT NULL,
            sale uuid UNIQUE NOT NULL REFERENCES money.journal(id),
            expense uuid UNIQUE NOT NULL REFERENCES money.journal(id),
            paid_at timestamptz NOT NULL DEFAULT now()
        );
        CREATE TABLE market.payment_events (
            id uuid PRIMARY KEY,
            order_id uuid NOT NULL REFERENCES market.settlements(order_id),
            processed_at timestamptz NOT NULL DEFAULT now()
        );
        CREATE TABLE market.entitlements (
            order_id uuid PRIMARY KEY REFERENCES market.settlements(order_id),
            granted_at timestamptz NOT NULL DEFAULT now(),
            revoked_at timestamptz
        );
        CREATE TABLE market.outbox (
            order_id uuid PRIMARY KEY REFERENCES market.settlements(order_id),
            topic text NOT NULL CHECK (topic='order.paid'),
            created_at timestamptz NOT NULL DEFAULT now(),
            delivered_at timestamptz
        );
        CREATE INDEX purchased_versions ON market.orders(buyer,version_id);
    END IF;
    PERFORM id,receipt,merchant,order_id,amount,currency,status FROM mock.notifications LIMIT 0;
    PERFORM order_id,receipt,sale,expense,paid_at FROM market.settlements LIMIT 0;
    PERFORM id,order_id,processed_at FROM market.payment_events LIMIT 0;
    PERFORM order_id,granted_at,revoked_at FROM market.entitlements LIMIT 0;
    PERFORM order_id,topic,created_at,delivered_at FROM market.outbox LIMIT 0;
    IF NOT EXISTS (SELECT FROM pg_trigger WHERE tgrelid='mock.notifications'::regclass
        AND tgname='keep_notifications' AND tgenabled IN ('O','A')) THEN
        RAISE EXCEPTION 'incomplete notifications' USING ERRCODE = 'NH002';
    END IF;

    IF to_regclass('market.refunds') IS NULL AND to_regclass('mock.refunds') IS NULL
       AND to_regclass('ops.refund_reviewers') IS NULL THEN
        CREATE TABLE ops.refund_reviewers(account_id uuid PRIMARY KEY REFERENCES people.accounts(id));
        CREATE TABLE market.refunds (
            id uuid PRIMARY KEY,
            order_id uuid NOT NULL REFERENCES market.settlements(order_id),
            client_key uuid NOT NULL,
            amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 100000),
            reason text NOT NULL CHECK(length(btrim(reason)) BETWEEN 1 AND 500),
            state text NOT NULL DEFAULT 'disputed' CHECK(state IN
                ('disputed','bank','unknown','review','rejected','paid')),
            actor uuid REFERENCES people.accounts(id),
            decision text,
            journal_id uuid UNIQUE REFERENCES money.journal(id),
            fee bigint CHECK(fee BETWEEN 0 AND amount),
            created_at timestamptz NOT NULL DEFAULT now(),
            UNIQUE(order_id,client_key),
            CHECK ((state='paid')=(journal_id IS NOT NULL)),
            CHECK ((state='paid')=(fee IS NOT NULL))
        );
        CREATE TABLE mock.refunds (
            id uuid PRIMARY KEY,
            receipt uuid NOT NULL REFERENCES mock.receipts(id),
            amount bigint NOT NULL CHECK(amount>0),
            channel text NOT NULL CHECK(channel IN ('refund','bank')),
            executed_at timestamptz NOT NULL DEFAULT now()
        );
        CREATE TRIGGER keep_refunds BEFORE UPDATE OR DELETE OR TRUNCATE ON mock.refunds
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE TABLE ops.refund_events (
            id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
            refund_id uuid NOT NULL REFERENCES market.refunds(id),
            actor uuid NOT NULL REFERENCES people.accounts(id),
            action text NOT NULL,
            reason text NOT NULL,
            recorded_at timestamptz NOT NULL DEFAULT now()
        );
        CREATE TRIGGER keep_refund_events BEFORE UPDATE OR DELETE OR TRUNCATE ON ops.refund_events
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE VIEW market.refund_totals AS
            SELECT order_id, sum(amount) FILTER(WHERE state <> 'rejected')::bigint AS reserved,
                   sum(amount) FILTER(WHERE state='paid')::bigint AS paid
            FROM market.refunds GROUP BY order_id;
    END IF;
    PERFORM id,order_id,client_key,amount,reason,state,actor,decision,journal_id,fee FROM market.refunds LIMIT 0;
    PERFORM id,receipt,amount,channel FROM mock.refunds LIMIT 0;
    PERFORM account_id FROM ops.refund_reviewers LIMIT 0;
    PERFORM refund_id,actor,action,reason FROM ops.refund_events LIMIT 0;
    PERFORM order_id,reserved,paid FROM market.refund_totals LIMIT 0;

    IF to_regclass('money.payouts') IS NULL AND to_regclass('mock.transfers') IS NULL
       AND to_regclass('money.destinations') IS NULL THEN
        CREATE TABLE ops.finance_mode (
            singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
            mode text NOT NULL CHECK(mode IN ('normal','draining','recovery'))
        );
        INSERT INTO ops.finance_mode(mode) VALUES('normal');
        ALTER TABLE money.accounts DROP CONSTRAINT accounts_check;
        ALTER TABLE money.accounts ADD CONSTRAINT accounts_check CHECK ((owner_kind,bucket,normal_side) IN (
            ('provider','settlement','debit'), ('seller','hold','credit'), ('seller','available','credit'),
            ('seller','reserved','credit'), ('platform','commission','credit'), ('platform','acquiring','debit')));
        ALTER TABLE money.journal DROP CONSTRAINT journal_effect_kind_check;
        ALTER TABLE money.journal ADD CONSTRAINT journal_effect_kind_check CHECK(effect_kind IN
            ('mock_sale','mock_fee','mock_reversal','mock_release','mock_reserve','mock_transfer'));
        CREATE FUNCTION money.check_payout() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF NEW.length<>2 OR NOT EXISTS (
              SELECT FROM money.postings d JOIN money.accounts a ON a.id=d.account_id
              JOIN money.postings c ON c.journal_id=d.journal_id JOIN money.accounts b ON b.id=c.account_id
              WHERE d.journal_id=NEW.id AND d.side='debit' AND c.side='credit'
                AND ((NEW.effect_kind='mock_release' AND a.bucket='hold' AND b.bucket='available' AND a.owner_id=b.owner_id)
                  OR (NEW.effect_kind='mock_reserve' AND a.bucket='available' AND b.bucket='reserved' AND a.owner_id=b.owner_id)
                  OR (NEW.effect_kind='mock_transfer' AND a.bucket='reserved' AND b.bucket='settlement'))
            ) THEN RAISE EXCEPTION 'invalid payout movement' USING ERRCODE='NH105'; END IF;
            RETURN NULL;
        END $$;
        CREATE CONSTRAINT TRIGGER payout_direction AFTER INSERT ON money.journal
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
            WHEN (NEW.effect_kind IN ('mock_release','mock_reserve','mock_transfer'))
            EXECUTE FUNCTION money.check_payout();
        CREATE TABLE money.destinations (
            id uuid PRIMARY KEY, seller uuid NOT NULL REFERENCES people.accounts(id),
            recipient text NOT NULL CHECK(recipient IN ('mock-a','mock-b')),
            verified_at timestamptz NOT NULL DEFAULT now(),
            usable_at timestamptz NOT NULL, current_version boolean NOT NULL DEFAULT true,
            UNIQUE(id,seller)
        );
        CREATE UNIQUE INDEX current_destination ON money.destinations(seller) WHERE current_version;
        CREATE TABLE money.payouts (
            id uuid PRIMARY KEY, order_id uuid NOT NULL REFERENCES market.settlements(order_id),
            seller uuid NOT NULL, destination uuid NOT NULL, session_id uuid NOT NULL,
            amount bigint NOT NULL CHECK(amount>0), expires_at timestamptz NOT NULL,
            state text NOT NULL DEFAULT 'quote' CHECK(state IN ('quote','pending','paid','declined','review')),
            released uuid UNIQUE REFERENCES money.journal(id), reserved uuid UNIQUE REFERENCES money.journal(id),
            completed uuid UNIQUE REFERENCES money.journal(id),
            FOREIGN KEY(destination,seller) REFERENCES money.destinations(id,seller)
        );
        CREATE UNIQUE INDEX one_transfer ON money.payouts(order_id) WHERE state IN ('pending','paid','review');
        CREATE TABLE mock.transfers (
            id uuid PRIMARY KEY, order_id uuid NOT NULL, destination uuid NOT NULL,
            amount bigint NOT NULL CHECK(amount>0), currency text NOT NULL CHECK(currency='RUB'),
            outcome text NOT NULL CHECK(outcome IN ('paid','declined','unsupported'))
        );
        CREATE TRIGGER keep_transfers BEFORE UPDATE OR DELETE OR TRUNCATE ON mock.transfers
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE VIEW money.reconciliation AS
            WITH local_ops AS (
                SELECT 'sale' AS kind,s.receipt AS key,s.order_id,o.amount,'paid' AS status,'' AS target
                FROM market.settlements s JOIN market.orders o ON o.id=s.order_id
                UNION ALL SELECT 'refund',id,order_id,amount,'paid','' FROM market.refunds WHERE state='paid'
                UNION ALL SELECT 'transfer',id,order_id,amount,state,destination::text FROM money.payouts WHERE state<>'quote'
            ), external_ops AS (
                SELECT 'sale' AS kind,id AS key,order_key AS order_id,amount,'paid' AS status,'' AS target
                FROM mock.receipts WHERE confirmed AND EXISTS(SELECT FROM mock.notifications n WHERE n.receipt=mock.receipts.id)
                UNION ALL SELECT 'refund',r.id,m.order_key,r.amount,'paid','' FROM mock.refunds r JOIN mock.receipts m ON m.id=r.receipt
                UNION ALL SELECT 'transfer',id,order_id,amount,outcome,destination::text FROM mock.transfers
            )
            SELECT kind,key,coalesce(l.order_id,e.order_id) AS order_id,l.amount AS local_minor,e.amount AS mock_minor,
                l.status AS local_state,e.status AS mock_state,
                coalesce((l.order_id,l.amount,l.status,l.target)=(e.order_id,e.amount,e.status,e.target),false) AS matched
            FROM local_ops l FULL JOIN external_ops e USING(kind,key);
    END IF;
    -- Одна выплата на заказ. До окончательного решения даже частичный спор
    -- блокирует весь заказ, включая подтверждение ранее созданной котировки.
    IF to_regclass('money.payout_shortfalls') IS NULL THEN
        CREATE OR REPLACE VIEW money.payable AS
            SELECT o.id,o.seller,o.title,o.amount-o.fee-coalesce(t.reserved,0)
             + (coalesce(t.reserved,0)*o.bps+5000)/10000 AS available
            FROM market.orders o JOIN market.settlements s ON s.order_id=o.id
            LEFT JOIN market.refund_totals t ON t.order_id=o.id
            WHERE s.paid_at<=now()-interval '14 days'
            AND NOT EXISTS(SELECT FROM market.refunds r WHERE r.order_id=o.id AND r.state NOT IN ('paid','rejected'))
            AND NOT EXISTS(SELECT FROM money.payouts p WHERE p.order_id=o.id AND p.state IN ('pending','paid','review'));

        -- Старые недоплаты требуют ручной сверки. Повторный перевод запрещён.
        CREATE VIEW money.payout_shortfalls AS
            SELECT p.order_id, o.amount-o.fee-p.amount-r.net AS outstanding
            FROM money.payouts p JOIN market.orders o ON o.id=p.order_id
            CROSS JOIN LATERAL (
                SELECT coalesce(sum(amount-fee),0)::bigint AS net FROM market.refunds
                WHERE order_id=p.order_id AND state='paid'
            ) r
            WHERE p.state='paid' AND o.amount-o.fee-p.amount>r.net
            AND NOT EXISTS(SELECT FROM market.refunds f WHERE f.order_id=p.order_id AND f.state NOT IN ('paid','rejected'));
    END IF;
    PERFORM order_id,outstanding FROM money.payout_shortfalls LIMIT 0;
    IF (SELECT count(*) FROM pg_trigger WHERE tgenabled IN ('O','A') AND
        ((tgrelid='money.journal'::regclass AND tgname='payout_direction') OR
        (tgrelid='mock.transfers'::regclass AND tgname='keep_transfers'))) <> 2 THEN
        RAISE EXCEPTION 'incomplete payout protection' USING ERRCODE='NH002';
    END IF;
    PERFORM mode FROM ops.finance_mode WHERE singleton;
    IF NOT FOUND THEN RAISE EXCEPTION 'missing finance mode' USING ERRCODE='NH002'; END IF;
    PERFORM id,order_id,seller,destination,amount,state,reserved,released,completed,session_id,expires_at FROM money.payouts LIMIT 0;
    PERFORM id,recipient,verified_at,usable_at,current_version FROM money.destinations LIMIT 0;
    PERFORM id,order_id,destination,amount,currency,outcome FROM mock.transfers LIMIT 0;
    PERFORM available FROM money.payable LIMIT 0;
    PERFORM kind,key,matched FROM money.reconciliation LIMIT 0;

    -- #45. Одна дополнительная операция только по подтверждённому остатку.
    IF to_regclass('money.corrections') IS NULL THEN
        ALTER TABLE mock.notifications ADD COLUMN received_at timestamptz NOT NULL DEFAULT now();
        CREATE TABLE money.corrections (
            order_id uuid PRIMARY KEY REFERENCES market.settlements(order_id),
            id uuid UNIQUE NOT NULL REFERENCES mock.transfers(id),
            actor uuid NOT NULL REFERENCES people.accounts(id),
            destination uuid NOT NULL REFERENCES money.destinations(id),
            reason text NOT NULL CHECK(length(btrim(reason)) BETWEEN 1 AND 500),
            amount bigint NOT NULL CHECK(amount>0),
            released uuid UNIQUE NOT NULL REFERENCES money.journal(id),
            reserved uuid UNIQUE NOT NULL REFERENCES money.journal(id),
            completed uuid UNIQUE NOT NULL REFERENCES money.journal(id),
            recorded_at timestamptz NOT NULL DEFAULT now()
        );
        CREATE TRIGGER keep_corrections BEFORE UPDATE OR DELETE OR TRUNCATE ON money.corrections
            FOR EACH STATEMENT EXECUTE FUNCTION money.reject_change();
        ALTER TABLE money.accounts DROP CONSTRAINT accounts_check;
        ALTER TABLE money.accounts ADD CONSTRAINT accounts_check CHECK ((owner_kind,bucket,normal_side) IN (
            ('provider','settlement','debit'), ('seller','hold','credit'), ('seller','available','credit'),
            ('seller','reserved','credit'), ('platform','commission','credit'), ('platform','acquiring','debit'),
            ('platform','compensation','debit'), ('platform','provider_due','credit')));
        ALTER TABLE money.journal DROP CONSTRAINT journal_effect_kind_check;
        ALTER TABLE money.journal ADD CONSTRAINT journal_effect_kind_check CHECK(effect_kind IN
            ('mock_sale','mock_fee','mock_reversal','mock_release','mock_reserve','mock_transfer','mock_compensation'));
        CREATE FUNCTION money.check_compensation() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF NEW.length<>2 OR (SELECT count(*) FROM money.postings p JOIN money.accounts a ON a.id=p.account_id
                WHERE p.journal_id=NEW.id AND (a.bucket,p.side) IN (('compensation','debit'),('provider_due','credit')))<>2
                OR NOT EXISTS(SELECT FROM market.refunds r JOIN money.postings p ON p.journal_id=r.journal_id
                    WHERE r.journal_id=NEW.id AND r.amount=p.amount_minor AND r.decision='compensate') THEN
                RAISE EXCEPTION 'invalid platform compensation' USING ERRCODE='NH105';
            END IF;
            RETURN NULL;
        END $$;
        CREATE CONSTRAINT TRIGGER compensation_direction AFTER INSERT ON money.journal
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.effect_kind='mock_compensation')
            EXECUTE FUNCTION money.check_compensation();
        ALTER VIEW money.reconciliation RENAME TO original_reconciliation;
        CREATE VIEW money.reconciliation AS
            SELECT * FROM money.original_reconciliation r WHERE kind<>'transfer'
                OR NOT EXISTS(SELECT FROM money.corrections c WHERE c.id=r.key)
            UNION ALL
            SELECT 'correction',c.id,c.order_id,c.amount,t.amount,'paid',t.outcome,
                coalesce((c.order_id,c.amount,c.destination,'paid')=(t.order_id,t.amount,t.destination,t.outcome),false)
            FROM money.corrections c LEFT JOIN mock.transfers t ON t.id=c.id;
        CREATE OR REPLACE VIEW money.payout_shortfalls AS
            SELECT p.order_id, o.amount-o.fee-p.amount-r.net AS outstanding
            FROM money.payouts p JOIN market.orders o ON o.id=p.order_id
            CROSS JOIN LATERAL (
                SELECT coalesce(sum(f.amount-f.fee),0)::bigint AS net FROM market.refunds f
                JOIN money.journal j ON j.id=f.journal_id
                WHERE f.order_id=p.order_id AND f.state='paid' AND j.effect_kind='mock_reversal'
            ) r
            WHERE p.state='paid' AND o.amount-o.fee-p.amount>r.net
            AND NOT EXISTS(SELECT FROM money.corrections c WHERE c.order_id=p.order_id)
            AND NOT EXISTS(SELECT FROM market.refunds f WHERE f.order_id=p.order_id AND f.state NOT IN ('paid','rejected'));
        -- Сверка экономического остатка независимо от построения снимков журнала.
        CREATE VIEW money.seller_mismatches AS
            WITH returned AS (
                SELECT r.order_id,sum(r.amount-r.fee) AS net FROM market.refunds r
                JOIN money.journal j ON j.id=r.journal_id AND j.effect_kind='mock_reversal'
                WHERE r.state='paid' GROUP BY r.order_id
            ), expected AS (
                SELECT o.seller,sum(o.amount-o.fee-coalesce(r.net,0)-coalesce(p.amount,0)-coalesce(c.amount,0)) AS held,
                    sum(CASE WHEN p.state IN ('pending','review') THEN p.amount ELSE 0 END) AS reserved
                FROM market.orders o JOIN market.settlements s ON s.order_id=o.id
                LEFT JOIN returned r ON r.order_id=o.id
                LEFT JOIN money.payouts p ON p.order_id=o.id AND p.state IN ('paid','pending','review')
                LEFT JOIN money.corrections c ON c.order_id=o.id GROUP BY o.seller
            ), actual AS (
                SELECT a.owner_id AS seller,sum(b.amount_minor) FILTER(WHERE a.bucket='hold') AS held,
                    sum(b.amount_minor) FILTER(WHERE a.bucket='reserved') AS reserved,
                    sum(b.amount_minor) FILTER(WHERE a.bucket='available') AS available
                FROM money.accounts a JOIN money.balance_snapshots b ON b.account_id=a.id
                WHERE a.owner_kind='seller' GROUP BY a.owner_id
            )
            SELECT seller FROM expected e FULL JOIN actual a USING(seller)
            WHERE coalesce(e.held,0)<>coalesce(a.held,0) OR coalesce(e.reserved,0)<>coalesce(a.reserved,0)
                OR coalesce(a.available,0)<>0;
    END IF;
    PERFORM seller FROM money.seller_mismatches LIMIT 0;
    PERFORM received_at FROM mock.notifications LIMIT 0;
    PERFORM completed,actor,reason FROM money.corrections LIMIT 0;
    IF (SELECT count(*) FROM pg_trigger WHERE tgenabled IN ('O','A') AND
        ((tgrelid='money.corrections'::regclass AND tgname='keep_corrections') OR
        (tgrelid='money.journal'::regclass AND tgname='compensation_direction'))) <> 2 THEN
        RAISE EXCEPTION 'incomplete adjustment protection' USING ERRCODE='NH002';
    END IF;

    IF to_regclass('ops.finance_owners') IS NULL AND to_regclass('ops.finance_access') IS NULL THEN
        CREATE TABLE ops.finance_owners(account_id uuid PRIMARY KEY REFERENCES people.accounts(id));
        CREATE TABLE ops.finance_access (
            id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
            actor uuid NOT NULL REFERENCES people.accounts(id),
            operation text NOT NULL CHECK(operation IN ('view','export')),
            allowed boolean NOT NULL,
            recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
        );
        CREATE TRIGGER keep_finance_access BEFORE UPDATE OR DELETE OR TRUNCATE ON ops.finance_access
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
    END IF;
    PERFORM account_id FROM ops.finance_owners LIMIT 0;
    PERFORM actor,operation,allowed,recorded_at FROM ops.finance_access LIMIT 0;
    IF NOT EXISTS(SELECT FROM pg_trigger WHERE tgrelid='ops.finance_access'::regclass
        AND tgname='keep_finance_access' AND tgenabled IN ('O','A')) THEN
        RAISE EXCEPTION 'incomplete owner audit' USING ERRCODE='NH002';
    END IF;

    -- #57: собственник управления отделён от владельца финансов.
    IF to_regclass('ops.admin_owners') IS NULL AND to_regclass('ops.role_events') IS NULL THEN
        ALTER TABLE ops.finance_access DROP CONSTRAINT finance_access_operation_check;
        ALTER TABLE ops.finance_access ADD CONSTRAINT finance_access_operation_check
            CHECK(operation IN ('view','export','payouts'));
        CREATE TABLE ops.admin_owners(account_id uuid PRIMARY KEY REFERENCES people.accounts(id));
        CREATE TABLE ops.role_events (
            id uuid PRIMARY KEY,
            actor uuid REFERENCES people.accounts(id),
            target uuid NOT NULL REFERENCES people.accounts(id),
            role text NOT NULL CHECK(role IN ('owner','moderator','reviewer')),
            enabled boolean NOT NULL,
            reason text NOT NULL CHECK(char_length(btrim(reason)) BETWEEN 1 AND 500),
            recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
        );
        CREATE INDEX role_events_time ON ops.role_events(recorded_at DESC,id DESC);
        CREATE TRIGGER keep_role_events BEFORE UPDATE OR DELETE OR TRUNCATE ON ops.role_events
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
    END IF;
    PERFORM account_id FROM ops.admin_owners LIMIT 0;
    PERFORM id,actor,target,role,enabled,reason,recorded_at FROM ops.role_events LIMIT 0;
    IF NOT EXISTS(SELECT FROM pg_trigger WHERE tgrelid='ops.role_events'::regclass
        AND tgname='keep_role_events' AND tgenabled IN ('O','A')) THEN
        RAISE EXCEPTION 'incomplete administration audit' USING ERRCODE='NH002';
    END IF;

    -- #59. Поддержка P27: новая роль и закрытая переписка.
    IF to_regclass('ops.support_agents') IS NULL AND to_regclass('ops.tickets') IS NULL
       AND to_regclass('ops.ticket_entries') IS NULL THEN
        ALTER TABLE ops.role_events DROP CONSTRAINT role_events_role_check;
        ALTER TABLE ops.role_events ADD CONSTRAINT role_events_role_check
            CHECK(role IN ('owner','moderator','reviewer','support'));

        CREATE TABLE ops.support_agents (
            account_id uuid PRIMARY KEY REFERENCES people.accounts(id)
        );
        CREATE TABLE ops.tickets (
            id uuid PRIMARY KEY,
            requester uuid NOT NULL REFERENCES people.accounts(id),
            assignee uuid REFERENCES people.accounts(id),
            subject text NOT NULL CHECK(char_length(btrim(subject)) BETWEEN 3 AND 120),
            created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
            closed_at timestamptz,
            CHECK(assignee IS DISTINCT FROM requester),
            CHECK(closed_at IS NULL OR assignee IS NOT NULL AND closed_at >= created_at)
        );
        CREATE INDEX tickets_requester_time ON ops.tickets(requester,created_at DESC,id DESC);
        CREATE INDEX tickets_assignee_time ON ops.tickets(assignee,created_at DESC,id DESC);
        CREATE INDEX tickets_open_time ON ops.tickets(created_at DESC,id DESC) WHERE closed_at IS NULL;

        CREATE TABLE ops.ticket_entries (
            id uuid PRIMARY KEY,
            ticket_id uuid NOT NULL REFERENCES ops.tickets(id),
            author uuid NOT NULL REFERENCES people.accounts(id),
            staff boolean NOT NULL,
            body text NOT NULL CHECK(char_length(btrim(body)) BETWEEN 1 AND 4000),
            created_at timestamptz NOT NULL DEFAULT clock_timestamp()
        );
        CREATE INDEX ticket_entries_time ON ops.ticket_entries(ticket_id,created_at DESC,id DESC);
    END IF;
    PERFORM account_id FROM ops.support_agents LIMIT 0;
    PERFORM id,requester,assignee,subject,created_at,closed_at FROM ops.tickets LIMIT 0;
    PERFORM id,ticket_id,author,staff,body,created_at FROM ops.ticket_entries LIMIT 0;

    -- #61. Неподтверждённая гостевая заявка существует вне очереди.
    IF to_regclass('ops.ticket_guest_access') IS NULL AND to_regclass('ops.ticket_guest_attempts') IS NULL THEN
        ALTER TABLE ops.tickets ALTER COLUMN requester DROP NOT NULL;
        ALTER TABLE ops.tickets DROP CONSTRAINT tickets_check;
        ALTER TABLE ops.tickets ADD CONSTRAINT tickets_distinct_participants
            CHECK(requester IS NULL OR assignee IS DISTINCT FROM requester);
        ALTER TABLE ops.ticket_entries ALTER COLUMN author DROP NOT NULL;
        ALTER TABLE ops.ticket_entries ADD CHECK(NOT staff OR author IS NOT NULL);

        CREATE TABLE ops.ticket_guest_access (
            id uuid PRIMARY KEY,
            ticket_id uuid UNIQUE REFERENCES ops.tickets(id),
            recipient text NOT NULL CHECK(octet_length(recipient) BETWEEN 3 AND 254),
            pending_subject text,
            pending_body text,
            proof bytea UNIQUE CHECK(octet_length(proof)=32),
            proof_expires timestamptz,
            session_digest bytea UNIQUE CHECK(octet_length(session_digest)=32),
            session_expires timestamptz,
            CHECK(ticket_id IS NULL OR ticket_id=id),
            CHECK((ticket_id IS NULL)=(pending_subject IS NOT NULL)
               AND (ticket_id IS NULL)=(pending_body IS NOT NULL)),
            CHECK((proof IS NULL)=(proof_expires IS NULL)),
            CHECK(ticket_id IS NOT NULL OR proof IS NOT NULL),
            CHECK((session_digest IS NULL)=(session_expires IS NULL)),
            CHECK(ticket_id IS NOT NULL OR session_digest IS NULL)
        );
        CREATE INDEX guest_pending_expiry ON ops.ticket_guest_access(proof_expires)
            WHERE ticket_id IS NULL;
        CREATE TABLE ops.ticket_guest_attempts (
            address_digest bytea NOT NULL CHECK(octet_length(address_digest)=32),
            created_at timestamptz NOT NULL DEFAULT clock_timestamp()
        );
        CREATE INDEX guest_attempts_recent ON ops.ticket_guest_attempts(created_at);
    END IF;
    PERFORM id,ticket_id,recipient,pending_subject,pending_body,proof,proof_expires,
        session_digest,session_expires FROM ops.ticket_guest_access LIMIT 0;
    PERFORM address_digest,created_at FROM ops.ticket_guest_attempts LIMIT 0;

    -- #63. Вложения хранятся вместе с сообщениями в закрытой схеме.
    IF to_regclass('ops.ticket_attachments') IS NULL THEN
        CREATE TABLE ops.ticket_attachments (
            id uuid PRIMARY KEY,
            ticket_entry_id uuid NOT NULL REFERENCES ops.ticket_entries(id),
            position smallint NOT NULL CHECK(position BETWEEN 1 AND 3),
            file_name text NOT NULL CHECK(char_length(file_name) BETWEEN 1 AND 124),
            kind text NOT NULL CHECK(kind IN ('jpg','txt','log')),
            content bytea NOT NULL CHECK(octet_length(content) BETWEEN 1 AND 1048576),
            UNIQUE(ticket_entry_id,position)
        );
    END IF;
    PERFORM id,ticket_entry_id,position,file_name,kind,content
        FROM ops.ticket_attachments LIMIT 0;

    -- #65. Кабинетные уведомления создаются в транзакции обращения.
    IF to_regclass('ops.notifications') IS NULL THEN
        CREATE TABLE ops.notifications (
            id uuid PRIMARY KEY,
            recipient uuid NOT NULL REFERENCES people.accounts(id),
            ticket_id uuid NOT NULL REFERENCES ops.tickets(id),
            entry_id uuid UNIQUE REFERENCES ops.ticket_entries(id),
            kind text NOT NULL CHECK(kind IN ('support_reply','support_closed')),
            created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
            read_at timestamptz,
            CHECK((kind='support_reply')=(entry_id IS NOT NULL))
        );
        CREATE UNIQUE INDEX notifications_ticket_closed ON ops.notifications(ticket_id)
            WHERE kind='support_closed';
        CREATE INDEX notifications_recipient_time ON ops.notifications(recipient,created_at DESC,id DESC);
        CREATE INDEX notifications_recipient_unread ON ops.notifications(recipient) WHERE read_at IS NULL;
    END IF;
    PERFORM id,recipient,ticket_id,entry_id,kind,created_at,read_at FROM ops.notifications LIMIT 0;

    -- #67. Получатель гостевого события определяется подтверждённым обращением.
    IF EXISTS (SELECT FROM pg_attribute WHERE attrelid='ops.notifications'::regclass
        AND attname='recipient' AND attnotnull AND NOT attisdropped) THEN
        ALTER TABLE ops.notifications ALTER COLUMN recipient DROP NOT NULL;
    END IF;
    CREATE INDEX IF NOT EXISTS notifications_guest_ticket_time
        ON ops.notifications(ticket_id,created_at DESC,id DESC) WHERE recipient IS NULL;

    -- #71. Без явной настройки уведомления поддержки включены.
    IF to_regclass('ops.notification_preferences') IS NULL THEN
        CREATE TABLE ops.notification_preferences (
            account_id uuid NOT NULL REFERENCES people.accounts(id) ON DELETE CASCADE,
            category text NOT NULL CHECK(category IN ('support_reply','support_closed')),
            channel text NOT NULL CONSTRAINT notification_preferences_channels_allowed CHECK(channel IN ('in_app','email')),
            enabled boolean NOT NULL,
            locale text NOT NULL DEFAULT 'ru',
            updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
            PRIMARY KEY(account_id,category,channel)
        );
    END IF;
    PERFORM account_id,category,channel,enabled,locale,updated_at
        FROM ops.notification_preferences LIMIT 0;

    -- #73. Почтовая очередь не хранит адрес или переписку.
    IF EXISTS (SELECT FROM pg_constraint WHERE conrelid='ops.notification_preferences'::regclass
               AND conname='notification_preferences_channel_check') THEN
        ALTER TABLE ops.notification_preferences
            DROP CONSTRAINT notification_preferences_channel_check,
            ADD CONSTRAINT notification_preferences_channels_allowed CHECK(channel IN ('in_app','email'));
    END IF;
    IF to_regclass('ops.notification_email_deliveries') IS NULL THEN
        CREATE TABLE ops.notification_email_deliveries (
            id uuid PRIMARY KEY,
            account_id uuid NOT NULL REFERENCES people.accounts(id) ON DELETE CASCADE,
            event_id uuid NOT NULL,
            kind text NOT NULL CHECK(kind IN ('support_reply','support_closed')),
            email_verified_at timestamptz NOT NULL,
            consent_at timestamptz NOT NULL,
            state text NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','sending','sent','cancelled','failed')),
            attempt smallint NOT NULL DEFAULT 0 CHECK(attempt BETWEEN 0 AND 5),
            next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(),
            lease_until timestamptz,
            finished_at timestamptz,
            UNIQUE (kind,event_id),
            CHECK ((state='sending')=(lease_until IS NOT NULL)),
            CHECK ((state IN ('sent','cancelled','failed'))=(finished_at IS NOT NULL))
        );
        CREATE INDEX notification_email_queued ON ops.notification_email_deliveries(next_attempt_at,id)
            WHERE state='queued';
        CREATE INDEX notification_email_sending ON ops.notification_email_deliveries(lease_until,id)
            WHERE state='sending';
    END IF;
    PERFORM id,account_id,event_id,kind,email_verified_at,consent_at,state,attempt,next_attempt_at,lease_until,finished_at
        FROM ops.notification_email_deliveries LIMIT 0;

    -- Проверка обязательных полей без чтения пользовательских строк.
    PERFORM id, public_id, email_norm, email_delivery, password_phc, status,
            email_verified_at, auth_epoch, created_at, updated_at FROM people.accounts LIMIT 0;
    PERFORM key, account_id, kind, created_at FROM people.usernames LIMIT 0;
    IF to_regclass('market.covers') IS NULL THEN
        CREATE TABLE market.covers (
            version_id uuid PRIMARY KEY REFERENCES market.versions(id) ON DELETE CASCADE,
            jpeg bytea NOT NULL CHECK(octet_length(jpeg) BETWEEN 1 AND 1048576)
        );
    END IF;
    PERFORM version_id,jpeg FROM market.covers LIMIT 0;
    IF to_regclass('market.gallery') IS NULL THEN
        ALTER TABLE market.products ADD COLUMN category text NOT NULL DEFAULT 'other'
            CHECK(category IN ('scripts','maps','vehicles','graphics','tools','other'));
        CREATE TABLE market.gallery (
            version_id uuid NOT NULL REFERENCES market.versions(id) ON DELETE CASCADE,
            slot smallint NOT NULL CHECK(slot BETWEEN 2 AND 4),
            jpeg bytea NOT NULL CHECK(octet_length(jpeg) BETWEEN 1 AND 1048576),
            PRIMARY KEY(version_id,slot)
        );
    END IF;
    PERFORM category FROM market.products LIMIT 0;
    PERFORM version_id,slot,jpeg FROM market.gallery LIMIT 0;
    IF to_regclass('market.author_drafts') IS NULL AND to_regclass('market.version_notes') IS NULL
       AND to_regclass('market.download_totals') IS NULL THEN
        CREATE TABLE market.author_drafts (
            product_id uuid PRIMARY KEY REFERENCES market.products(id),
            title text NOT NULL CHECK(char_length(title) BETWEEN 1 AND 100),
            description text NOT NULL CHECK(char_length(description)<=2000),
            category text NOT NULL CHECK(category IN ('scripts','maps','vehicles','graphics','tools','other'))
        );
        CREATE TABLE market.version_notes (
            version_id uuid PRIMARY KEY REFERENCES market.versions(id),
            title text NOT NULL CHECK(char_length(title) BETWEEN 1 AND 100),
            description text NOT NULL CHECK(char_length(description)<=2000),
            category text NOT NULL CHECK(category IN ('scripts','maps','vehicles','graphics','tools','other')),
            label text NOT NULL CHECK(label ~ '^[A-Za-z0-9._+-]{0,32}$'),
            changelog text NOT NULL CHECK(char_length(changelog)<=1000)
        );
        -- Прежние версии получают только известные метаданные; номера не выдумываем.
        INSERT INTO market.version_notes(version_id,title,description,category,label,changelog)
            SELECT v.id,p.title,p.description,p.category,'','' FROM market.versions v
            JOIN market.products p ON p.id=v.product_id;
        CREATE TRIGGER keep_version_notes BEFORE UPDATE OR DELETE OR TRUNCATE ON market.version_notes
            FOR EACH STATEMENT EXECUTE FUNCTION market.reject_change();
        CREATE TABLE market.download_totals (
            version_id uuid PRIMARY KEY REFERENCES market.versions(id),
            total bigint NOT NULL CHECK(total>=0)
        );
        CREATE INDEX orders_seller_version ON market.orders(seller,version_id);
    END IF;
    PERFORM product_id,title,description,category FROM market.author_drafts LIMIT 0;
    PERFORM version_id,title,description,category,label,changelog FROM market.version_notes LIMIT 0;
    PERFORM version_id,total FROM market.download_totals LIMIT 0;
    IF NOT EXISTS(SELECT FROM pg_trigger WHERE tgrelid='market.version_notes'::regclass
         AND tgname='keep_version_notes' AND tgenabled IN ('O','A')) THEN
        RAISE EXCEPTION 'incomplete author cabinet' USING ERRCODE='NH002';
    END IF;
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
