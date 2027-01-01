use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{Error, Listing, Resource, Resources, Version};

#[derive(sqlx::FromRow)]
pub struct StorageLimits {
    pub max_total_bytes: i64,
    pub max_total_files: i64,
    pub max_owner_bytes: i64,
    pub max_owner_files: i64,
}

#[derive(sqlx::FromRow)]
pub struct Archive {
    pub id: Uuid,
    pub size_bytes: i64,
    pub sha256: Vec<u8>,
}

pub struct ScanClaim {
    transaction: Transaction<'static, Postgres>,
    pub archive: Archive,
}

impl ScanClaim {
    /// Временная неисправность не превращается в отказ по содержимому.
    pub async fn retry(mut self) -> Result<(), Error> {
        sqlx::query(
            "UPDATE market.versions SET scan_failures = LEAST(scan_failures + 1, 1000000), \
             scan_retry_at = now() + LEAST(300, 3 * power(2, LEAST(scan_failures, 6))) * interval '1 second', \
             reason = 'Проверка временно недоступна, она будет повторена.' \
             WHERE id = $1 AND state = 'quarantine'",
        )
        .bind(self.archive.id)
        .execute(&mut *self.transaction)
        .await?;
        self.transaction.commit().await?;
        Ok(())
    }

    pub async fn finish(mut self, result: Result<(), &str>) -> Result<(), Error> {
        let (state, reason) = match result {
            Ok(()) => ("pending_review", ""),
            Err(reason) => ("rejected", reason),
        };
        sqlx::query("UPDATE market.versions SET state = $2, reason = $3 WHERE id = $1 AND state = 'quarantine'")
            .bind(self.archive.id).bind(state).bind(reason)
            .execute(&mut *self.transaction).await?;
        self.transaction.commit().await?;
        Ok(())
    }
}

impl Resources {
    /// Сериализует сверку UUID с загрузчиками, удерживая блокировку до конца операции.
    pub async fn lock_unregistered(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        id: Uuid,
    ) -> Result<bool, Error> {
        let found: Option<bool> = sqlx::query_scalar(
            "SELECT singleton FROM ops.storage_limits WHERE singleton = true FOR UPDATE",
        )
        .fetch_optional(&mut **transaction)
        .await?;
        if found != Some(true) {
            return Err(Error::CapacityUnavailable);
        }
        let registered: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM market.versions WHERE id = $1)")
                .bind(id)
                .fetch_one(&mut **transaction)
                .await?;
        Ok(!registered)
    }

    /// Общая блокировка не позволяет новым загрузкам менять каталог во время сверки.
    pub async fn audit_archives(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<Archive>, Error> {
        let found: Option<bool> = sqlx::query_scalar(
            "SELECT singleton FROM ops.storage_limits WHERE singleton = true FOR UPDATE",
        )
        .fetch_optional(&mut **transaction)
        .await?;
        if found != Some(true) {
            return Err(Error::CapacityUnavailable);
        }
        Ok(
            sqlx::query_as("SELECT id, size_bytes, sha256 FROM market.versions ORDER BY id")
                .fetch_all(&mut **transaction)
                .await?,
        )
    }

    pub async fn create(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        title: &str,
        description: &str,
    ) -> Result<Uuid, Error> {
        let title = title.trim();
        let description = description.trim();
        if !(1..=100).contains(&title.chars().count()) || title.chars().any(char::is_control) {
            return Err(Error::Invalid(
                "Заголовок должен содержать от 1 до 100 символов.",
            ));
        }
        if description.chars().count() > 2000 || description.contains('\0') {
            return Err(Error::Invalid(
                "Описание должно содержать до 2000 символов.",
            ));
        }
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO market.products (id, owner_id, title, description) VALUES ($1, $2, $3, $4)")
            .bind(id).bind(owner).bind(title).bind(description).execute(&mut **transaction).await?;
        Ok(id)
    }

    pub async fn owned(&self, owner: Uuid, page: Pagination) -> Result<Page<Resource>, Error> {
        let (at, id, limit) = page.bounds();
        let rows = sqlx::query_as(
            "SELECT id, title, description, (extract(epoch FROM created_at) * 1000000)::bigint
             FROM market.products WHERE owner_id = $1
               AND ($2::bigint IS NULL OR (created_at, id) <
                    (TIMESTAMPTZ 'epoch' + $2::bigint * interval '1 microsecond', $3::uuid))
             ORDER BY created_at DESC, id DESC LIMIT $4",
        )
        .bind(owner)
        .bind(at)
        .bind(id)
        .bind(limit)
        .fetch_all(&self.0)
        .await?;
        Ok(Page::from_rows(rows, |(id, title, description, at)| {
            (
                Resource {
                    id,
                    title,
                    description,
                },
                at,
                id,
            )
        }))
    }

    pub async fn draft(&self, owner: Uuid, id: Uuid) -> Result<Resource, Error> {
        sqlx::query_as(
            "SELECT id, title, description FROM market.products WHERE id = $1 AND owner_id = $2",
        )
        .bind(id)
        .bind(owner)
        .fetch_optional(&self.0)
        .await?
        .ok_or(Error::NotFound)
    }

    pub async fn versions(
        &self,
        owner: Uuid,
        resource: Uuid,
        page: Pagination,
    ) -> Result<Page<Version>, Error> {
        let (at, id, limit) = page.bounds();
        let rows = sqlx::query_as(
            "SELECT v.id, v.state, v.reason, (extract(epoch FROM v.created_at) * 1000000)::bigint
             FROM market.versions v JOIN market.products p ON p.id = v.product_id
             WHERE p.id = $1 AND p.owner_id = $2
               AND ($3::bigint IS NULL OR (v.created_at, v.id) <
                    (TIMESTAMPTZ 'epoch' + $3::bigint * interval '1 microsecond', $4::uuid))
             ORDER BY v.created_at DESC, v.id DESC LIMIT $5",
        )
        .bind(resource)
        .bind(owner)
        .bind(at)
        .bind(id)
        .bind(limit)
        .fetch_all(&self.0)
        .await?;
        Ok(Page::from_rows(rows, |(id, state, reason, at)| {
            (Version { id, state, reason }, at, id)
        }))
    }

    /// Лимиты блокируются до записи файла и удерживаются до фиксации версии.
    pub async fn reserve_capacity(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        incoming: i64,
    ) -> Result<StorageLimits, Error> {
        let limits: StorageLimits = sqlx::query_as(
            "SELECT max_total_bytes, max_total_files, max_owner_bytes, max_owner_files \
             FROM ops.storage_limits WHERE singleton = true FOR UPDATE",
        )
        .fetch_optional(&mut **transaction)
        .await?
        .ok_or(Error::CapacityUnavailable)?;
        let (owner_bytes, owner_files): (i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(v.size_bytes), 0)::bigint, COUNT(*)::bigint \
             FROM market.versions v JOIN market.products p ON p.id = v.product_id WHERE p.owner_id = $1",
        )
        .bind(owner)
        .fetch_one(&mut **transaction)
        .await?;
        if incoming <= 0
            || owner_bytes
                .checked_add(incoming)
                .is_none_or(|total| total > limits.max_owner_bytes)
            || owner_files >= limits.max_owner_files
        {
            return Err(Error::Quota);
        }
        Ok(limits)
    }

    pub async fn enqueue(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        resource: Uuid,
        archive: &Archive,
    ) -> Result<(), Error> {
        self.enqueue_version(transaction, owner, resource, archive, false)
            .await
    }
    pub async fn enqueue_version(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        resource: Uuid,
        archive: &Archive,
        paid: bool,
    ) -> Result<(), Error> {
        let result = sqlx::query(
            "INSERT INTO market.versions (id, product_id, size_bytes, sha256, delivery)
             SELECT $1, p.id, $4, $5, $6 FROM market.products p WHERE p.id = $2 AND p.owner_id = $3",
        ).bind(archive.id).bind(resource).bind(owner).bind(archive.size_bytes).bind(&archive.sha256).bind(if paid {"entitled"} else {"free"})
            .execute(&mut **transaction).await;
        match result {
            Ok(row) if row.rows_affected() == 1 => Ok(()),
            Ok(_) => Err(Error::NotFound),
            Err(error)
                if error
                    .as_database_error()
                    .is_some_and(|db| db.is_unique_violation()) =>
            {
                Err(Error::Conflict)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub async fn claim_scan(&self) -> Result<Option<ScanClaim>, Error> {
        let mut transaction = self.0.begin().await?;
        // После обрыва процесса блокировка освобождается, запись остаётся в очереди.
        let archive = sqlx::query_as(
            "SELECT id, size_bytes, sha256 FROM market.versions WHERE state = 'quarantine' AND (scan_retry_at IS NULL OR scan_retry_at <= now())
             ORDER BY created_at, id LIMIT 1 FOR UPDATE SKIP LOCKED",
        ).fetch_optional(&mut *transaction).await?;
        Ok(archive.map(|archive| ScanClaim {
            transaction,
            archive,
        }))
    }

    pub async fn latest_free(&self) -> Result<Vec<Resource>, Error> {
        Ok(sqlx::query_as(
            "SELECT p.id, p.title, left(p.description,140) AS description
             FROM market.versions v JOIN market.products p ON p.id = v.product_id
             WHERE p.game = 'mta' AND v.state = 'published' AND v.delivery = 'free'
             ORDER BY v.published_at DESC, v.id DESC LIMIT 4",
        )
        .fetch_all(&self.0)
        .await?)
    }

    pub async fn classify(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        category: &str,
    ) -> Result<(), Error> {
        if !super::valid_category(category) {
            return Err(Error::Invalid("Выберите категорию."));
        }
        sqlx::query("UPDATE market.products SET category=$2 WHERE id=$1")
            .bind(id)
            .bind(category)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub async fn gallery_slots(&self, version: Uuid) -> Result<Vec<i16>, Error> {
        Ok(
            sqlx::query_scalar("SELECT slot FROM market.gallery WHERE version_id=$1 ORDER BY slot")
                .bind(version)
                .fetch_all(&self.0)
                .await?,
        )
    }

    pub async fn store_gallery(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        version: Uuid,
        slot: i16,
        jpeg: Vec<u8>,
    ) -> Result<(), Error> {
        sqlx::query("INSERT INTO market.gallery(version_id,slot,jpeg) VALUES($1,$2,$3)")
            .bind(version)
            .bind(slot)
            .bind(jpeg)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub async fn gallery_image(
        &self,
        version: Uuid,
        slot: i16,
        actor: Option<Uuid>,
    ) -> Result<Vec<u8>, Error> {
        sqlx::query_scalar("SELECT c.jpeg FROM market.gallery c JOIN market.versions v ON v.id=c.version_id
          JOIN market.products p ON p.id=v.product_id WHERE v.id=$1 AND c.slot=$3 AND v.delivery='free' AND
          (v.state='published' OR (v.state='pending_review' AND p.owner_id<>$2
          AND EXISTS(SELECT FROM ops.publication_moderators WHERE account_id=$2)))")
          .bind(version).bind(actor).bind(slot).fetch_optional(&self.0).await?.ok_or(Error::NotFound)
    }

    pub async fn history(&self, id: Uuid) -> Result<Vec<(String, bool)>, Error> {
        Ok(sqlx::query_as(
            "SELECT to_char(published_at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI'),state='published'
          FROM market.versions WHERE product_id=$1 AND delivery='free' AND published_at IS NOT NULL
          ORDER BY published_at DESC,id DESC LIMIT 50",
        )
        .bind(id)
        .fetch_all(&self.0)
        .await?)
    }

    pub async fn store_cover(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        version: Uuid,
        jpeg: Vec<u8>,
    ) -> Result<(), Error> {
        sqlx::query("INSERT INTO market.covers(version_id,jpeg) VALUES($1,$2)")
            .bind(version)
            .bind(jpeg)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub async fn cover(&self, version: Uuid, actor: Option<Uuid>) -> Result<Vec<u8>, Error> {
        sqlx::query_scalar(
            "SELECT c.jpeg FROM market.covers c JOIN market.versions v ON v.id=c.version_id
          JOIN market.products p ON p.id=v.product_id WHERE v.id=$1 AND v.delivery='free' AND
          (v.state='published' OR (v.state='pending_review' AND p.owner_id<>$2
          AND EXISTS(SELECT FROM ops.publication_moderators WHERE account_id=$2)))",
        )
        .bind(version)
        .bind(actor)
        .fetch_optional(&self.0)
        .await?
        .ok_or(Error::NotFound)
    }

    const PUBLIC: &'static str =
        "SELECT p.id, v.id AS version,p.title,p.description,p.category,u.key AS author,
        to_char(v.published_at AT TIME ZONE 'UTC','DD.MM.YYYY') AS published,
        CASE WHEN v.size_bytes<1024 THEN v.size_bytes::text||' Б'
             WHEN v.size_bytes<1048576 THEN round(v.size_bytes::numeric/1024,1)::text||' КиБ'
             ELSE round(v.size_bytes::numeric/1048576,1)::text||' МиБ' END AS size,
        EXISTS(SELECT FROM market.covers WHERE version_id=v.id) AS covered,
        (extract(epoch FROM v.published_at)*1000000)::bigint AS micros
        FROM market.versions v JOIN market.products p ON p.id=v.product_id
        JOIN people.usernames u ON u.account_id=p.owner_id AND u.kind='current'
        WHERE p.game='mta' AND v.state='published' AND v.delivery='free'";

    pub async fn catalog(
        &self,
        page: Pagination,
        term: &str,
        oldest: bool,
        category: &str,
        author: &str,
    ) -> Result<Page<Listing>, Error> {
        let (at, id, limit) = page.bounds();
        let (cmp, dir) = if oldest { (">", "ASC") } else { ("<", "DESC") };
        // Локаль C в нативной БД не гарантирует регистронезависимый поиск кириллицы.
        let sql = format!(
            "{} AND ($4='' OR strpos(lower(translate(p.title||' '||p.description||' @'||u.key,
            'АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ','абвгдеёжзийклмнопрстуфхцчшщъыьэюя')), $4)>0)
            AND ($5='' OR p.category=$5) AND ($6='' OR u.key=$6) AND ($1::bigint IS NULL OR (v.published_at,v.id) {cmp}
              (TIMESTAMPTZ 'epoch'+ $1::bigint * interval '1 microsecond',$2::uuid))
            ORDER BY v.published_at {dir},v.id {dir} LIMIT $3",
            Self::PUBLIC
        );
        let rows = sqlx::query_as::<_, Listing>(&sql)
            .bind(at)
            .bind(id)
            .bind(limit)
            .bind(term.to_lowercase())
            .bind(category)
            .bind(author)
            .fetch_all(&self.0)
            .await?;
        Ok(Page::from_rows(rows, |row| {
            let at = row.micros;
            let id = row.version;
            (row, at, id)
        }))
    }

    pub async fn published(&self, id: Uuid) -> Result<Listing, Error> {
        sqlx::query_as(&format!("{} AND p.id=$1", Self::PUBLIC))
            .bind(id)
            .fetch_optional(&self.0)
            .await?
            .ok_or(Error::NotFound)
    }

    pub async fn download(&self, version: Uuid) -> Result<Archive, Error> {
        sqlx::query_as("SELECT id, size_bytes, sha256 FROM market.versions WHERE id = $1 AND state = 'published' AND delivery = 'free'")
            .bind(version).fetch_optional(&self.0).await?.ok_or(Error::NotFound)
    }

    pub async fn published_version(&self, resource: Uuid) -> Result<Uuid, Error> {
        sqlx::query_scalar(
            "SELECT id FROM market.versions WHERE product_id = $1 AND state = 'published' AND delivery = 'free'",
        )
        .bind(resource)
        .fetch_optional(&self.0)
        .await?
        .ok_or(Error::NotFound)
    }
}

impl Resources {
    pub async fn record_check(
        &self,
        archive: &Archive,
        source: &str,
        verdict: &str,
        engine: Option<&str>,
    ) -> Result<bool, Error> {
        sqlx::query(
            "INSERT INTO market.antivirus_events
             (version_id, sha256, source, verdict, engine_database) VALUES ($1,$2,$3,$4,$5)",
        )
        .bind(archive.id)
        .bind(&archive.sha256)
        .bind(source)
        .bind(verdict)
        .bind(engine)
        .execute(&self.0)
        .await?;
        self.blocked(archive).await
    }

    pub async fn blocked(&self, archive: &Archive) -> Result<bool, Error> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM market.antivirus_events e
             WHERE sha256=$1 AND verdict='found' AND NOT EXISTS
             (SELECT FROM market.antivirus_reviews WHERE detection=e.event_id))",
        )
        .bind(&archive.sha256)
        .fetch_one(&self.0)
        .await?)
    }

    pub async fn due_archive(
        &self,
    ) -> Result<Option<(Archive, Transaction<'static, Postgres>)>, Error> {
        let mut guard = self.0.begin().await?;
        // Один фоновый обработчик на базу. Отдельный запрос после захвата
        // блокировки видит результат предыдущего прохода в READ COMMITTED.
        let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(7813, 8)")
            .fetch_one(&mut *guard)
            .await?;
        if !acquired {
            return Ok(None);
        }
        let archive = sqlx::query_as(
            "SELECT id, size_bytes, sha256 FROM market.versions v
             LEFT JOIN LATERAL (
                 SELECT checked_at, verdict FROM market.antivirus_events
                 WHERE version_id=v.id AND source='catalog'
                 ORDER BY checked_at DESC LIMIT 1
             ) last_scan ON true
             WHERE state IN ('published','offered') AND (checked_at IS NULL OR checked_at <= now() -
                 CASE WHEN verdict='error' THEN interval '5 minutes' ELSE interval '24 hours' END)
             ORDER BY checked_at NULLS FIRST, id LIMIT 1",
        )
        .fetch_optional(&mut *guard)
        .await?;
        Ok(archive.map(|item| (item, guard)))
    }
}
