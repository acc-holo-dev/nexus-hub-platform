use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{Error, Resources};

#[derive(sqlx::FromRow)]
pub struct AuthorResource {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    pub category: String,
    pub state: String,
    pub live: bool,
    pub downloads: i64,
    pub sales: i64,
    pub micros: i64,
}

impl AuthorResource {
    pub fn status(&self) -> &str {
        super::status_name(&self.state)
    }
    pub fn category_name(&self) -> &str {
        super::CATEGORIES
            .iter()
            .find(|(k, _)| *k == self.category)
            .map(|(_, n)| *n)
            .unwrap_or("Прочее")
    }
}

#[derive(sqlx::FromRow)]
pub struct AuthorStats {
    pub total: i64,
    pub active: i64,
    pub pending: i64,
    pub downloads: i64,
    pub sales: i64,
}

// Показатели относятся ко всему ресурсу, в том числе к архивным версиям.
const SELECT: &str = "SELECT p.id,coalesce(d.title,p.title) AS title,
    coalesce(d.description,p.description) AS description,coalesce(d.category,p.category) AS category,
    coalesce((SELECT state FROM market.versions WHERE product_id=p.id ORDER BY created_at DESC,id DESC LIMIT 1),'draft') AS state,
    EXISTS(SELECT FROM market.versions WHERE product_id=p.id AND state IN ('published','offered')) AS live,
    coalesce((SELECT sum(c.total)::bigint FROM market.versions v JOIN market.download_totals c ON c.version_id=v.id WHERE v.product_id=p.id),0) AS downloads,
    (SELECT count(*) FROM market.orders o JOIN market.settlements s ON s.order_id=o.id JOIN market.versions v ON v.id=o.version_id WHERE v.product_id=p.id AND o.seller=p.owner_id) AS sales,
    (extract(epoch FROM p.created_at)*1000000)::bigint AS micros FROM market.products p LEFT JOIN market.author_drafts d ON d.product_id=p.id";

impl Resources {
    pub async fn author_resources(
        &self,
        owner: Uuid,
        page: Pagination,
    ) -> Result<Page<AuthorResource>, Error> {
        let (at, id, limit) = page.bounds();
        let rows=sqlx::query_as::<_,AuthorResource>(&format!("{SELECT} WHERE p.owner_id=$1
            AND ($2::bigint IS NULL OR (p.created_at,p.id)<(TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
            ORDER BY p.created_at DESC,p.id DESC LIMIT $4"))
            .bind(owner).bind(at).bind(id).bind(limit).fetch_all(&self.0).await?;
        Ok(Page::from_rows(rows, |r| {
            let (at, id) = (r.micros, r.id);
            (r, at, id)
        }))
    }
    pub async fn author_resource(&self, owner: Uuid, id: Uuid) -> Result<AuthorResource, Error> {
        sqlx::query_as(&format!("{SELECT} WHERE p.owner_id=$1 AND p.id=$2"))
            .bind(owner)
            .bind(id)
            .fetch_optional(&self.0)
            .await?
            .ok_or(Error::NotFound)
    }
    pub async fn author_stats(&self, owner: Uuid) -> Result<AuthorStats, Error> {
        Ok(sqlx::query_as("SELECT count(*) AS total,
            count(*) FILTER(WHERE EXISTS(SELECT FROM market.versions WHERE product_id=p.id AND state IN ('published','offered'))) AS active,
            count(*) FILTER(WHERE EXISTS(SELECT FROM market.versions WHERE product_id=p.id AND state IN ('quarantine','pending_review'))) AS pending,
            coalesce((SELECT sum(c.total)::bigint FROM market.download_totals c JOIN market.versions v ON v.id=c.version_id JOIN market.products x ON x.id=v.product_id WHERE x.owner_id=$1),0) AS downloads,
            (SELECT count(*) FROM market.orders o JOIN market.settlements s ON s.order_id=o.id WHERE o.seller=$1) AS sales
            FROM market.products p WHERE p.owner_id=$1")
            .bind(owner).fetch_one(&self.0).await?)
    }

    pub async fn edit_draft(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
        title: &str,
        description: &str,
        category: &str,
    ) -> Result<(), Error> {
        let (title, description) = super::validate_text(title, description)?;
        if !super::valid_category(category) {
            return Err(Error::Invalid("Выберите категорию."));
        }
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM market.products WHERE id=$1 AND owner_id=$2 FOR UPDATE",
        )
        .bind(id)
        .bind(owner)
        .fetch_optional(&mut **tx)
        .await?;
        if found.is_none() {
            return Err(Error::NotFound);
        }
        sqlx::query("INSERT INTO market.author_drafts(product_id,title,description,category) VALUES($1,$2,$3,$4)
            ON CONFLICT(product_id) DO UPDATE SET title=excluded.title,description=excluded.description,category=excluded.category")
            .bind(id).bind(title).bind(description).bind(category).execute(&mut **tx).await?;
        Ok(())
    }

    pub async fn snapshot(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        version: Uuid,
        label: &str,
        changelog: &str,
    ) -> Result<(), Error> {
        let label = label.trim();
        let changelog = changelog.trim();
        if label.len() > 32
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+_".contains(&b))
            || changelog.chars().count() > 1000
            || changelog.contains('\0')
        {
            return Err(Error::Invalid(
                "Номер версии: до 32 латинских символов, цифр и .-+_; изменения: до 1000 символов.",
            ));
        }
        // Снимок неизменяем после загрузки. Модератор проверяет именно его.
        sqlx::query("INSERT INTO market.version_notes(version_id,title,description,category,label,changelog)
            SELECT v.id,coalesce(d.title,p.title),coalesce(d.description,p.description),coalesce(d.category,p.category),$2,$3
            FROM market.versions v JOIN market.products p ON p.id=v.product_id LEFT JOIN market.author_drafts d ON d.product_id=p.id WHERE v.id=$1")
            .bind(version).bind(label).bind(changelog).execute(&mut **tx).await?;
        Ok(())
    }
    pub async fn count_download(&self, version: Uuid) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO market.download_totals(version_id,total) VALUES($1,1)
            ON CONFLICT(version_id) DO UPDATE SET total=market.download_totals.total+1",
        )
        .bind(version)
        .execute(&self.0)
        .await?;
        Ok(())
    }
}
