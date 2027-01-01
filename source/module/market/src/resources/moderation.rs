use nexus_foundation::{Page, Pagination};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{Archive, Error, Resources, Review, ReviewItem};

impl Resources {
    pub async fn set_moderator(&self, username: &str, enabled: bool) -> Result<(), Error> {
        let account: Uuid = sqlx::query_scalar(
            "SELECT a.id FROM people.accounts a JOIN people.usernames u ON u.account_id = a.id
             WHERE u.key = $1 AND u.kind = 'current' AND a.status = 'active'",
        )
        .bind(username.trim().to_ascii_lowercase())
        .fetch_optional(&self.0)
        .await?
        .ok_or(Error::NotFound)?;
        let statement = if enabled {
            "INSERT INTO ops.publication_moderators (account_id) VALUES ($1) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM ops.publication_moderators WHERE account_id = $1"
        };
        sqlx::query(statement)
            .bind(account)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn can_moderate(&self, actor: Uuid) -> Result<bool, Error> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM ops.publication_moderators WHERE account_id = $1)",
        )
        .bind(actor)
        .fetch_one(&self.0)
        .await?)
    }

    pub async fn review_queue(
        &self,
        actor: Uuid,
        page: Pagination,
    ) -> Result<Page<ReviewItem>, Error> {
        if !self.can_moderate(actor).await? {
            return Err(Error::Forbidden);
        }
        let (at, id, limit) = page.bounds();
        let rows = sqlx::query_as(
            "SELECT ARRAY(SELECT slot FROM market.gallery WHERE version_id=v.id ORDER BY slot), EXISTS(SELECT FROM market.covers WHERE version_id=v.id),v.delivery='entitled', v.id, coalesce(n.title,p.title), coalesce(n.description,p.description), u.key, coalesce(n.category,p.category),coalesce(n.label,''),coalesce(n.changelog,''), COUNT(*) OVER (), EXTRACT(epoch FROM now() - MIN(v.created_at) OVER ())::bigint, (extract(epoch FROM v.created_at) * 1000000)::bigint
             FROM market.versions v JOIN market.products p ON p.id = v.product_id
             JOIN people.usernames u ON u.account_id = p.owner_id AND u.kind = 'current' LEFT JOIN market.version_notes n ON n.version_id=v.id
             WHERE v.state = 'pending_review' AND p.owner_id <> $1 AND v.delivery IN ('free','entitled')
               AND ($2::bigint IS NULL OR (v.created_at, v.id) >
                    (TIMESTAMPTZ 'epoch' + $2::bigint * interval '1 microsecond', $3::uuid))
             ORDER BY v.created_at ASC, v.id ASC LIMIT $4",
        ).bind(actor).bind(at).bind(id).bind(limit).fetch_all(&self.0).await?;
        Ok(Page::from_rows(
            rows,
            |(
                slots,
                covered,
                paid,
                version_id,
                title,
                description,
                author,
                category,
                label,
                changelog,
                remaining,
                oldest_seconds,
                at,
            )| {
                (
                    ReviewItem {
                        slots,
                        covered,
                        paid,
                        version_id,
                        title,
                        description,
                        author,
                        category,
                        label,
                        changelog,
                        remaining,
                        oldest_seconds,
                    },
                    at,
                    version_id,
                )
            },
        ))
    }

    pub async fn review_archive(&self, actor: Uuid, version: Uuid) -> Result<Archive, Error> {
        if !self.can_moderate(actor).await? {
            return Err(Error::Forbidden);
        }
        sqlx::query_as(
            "SELECT v.id, v.size_bytes, v.sha256 FROM market.versions v JOIN market.products p ON p.id = v.product_id
             WHERE v.id = $1 AND v.state = 'pending_review' AND v.delivery IN ('free','entitled') AND p.owner_id <> $2
             AND EXISTS (SELECT 1 FROM ops.publication_moderators WHERE account_id = $2)",
        ).bind(version).bind(actor).fetch_optional(&self.0).await?.ok_or(Error::NotFound)
    }

    pub async fn approval_archive(&self, actor: Uuid, version: Uuid) -> Result<Archive, Error> {
        if !self.can_moderate(actor).await? {
            return Err(Error::Forbidden);
        }
        let (id, size_bytes, sha256, owner, state): (Uuid, i64, Vec<u8>, Uuid, String) =
            sqlx::query_as(
                "SELECT v.id, v.size_bytes, v.sha256, p.owner_id, v.state FROM market.versions v \
                 JOIN market.products p ON p.id = v.product_id WHERE v.id = $1 AND v.delivery IN ('free','entitled')",
            )
            .bind(version)
            .fetch_optional(&self.0)
            .await?
            .ok_or(Error::NotFound)?;
        if owner == actor {
            return Err(Error::Forbidden);
        }
        if state != "pending_review" {
            return Err(Error::Conflict);
        }
        Ok(Archive {
            id,
            size_bytes,
            sha256,
        })
    }

    pub async fn review(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor: Uuid,
        version: Uuid,
        decision: Review,
        note: &str,
    ) -> Result<(), Error> {
        let note = reason(note)?;
        let role: Option<Uuid> = sqlx::query_scalar(
            "SELECT account_id FROM ops.publication_moderators WHERE account_id = $1 FOR SHARE",
        )
        .bind(actor)
        .fetch_optional(&mut **tx)
        .await?;
        if role.is_none() {
            return Err(Error::Forbidden);
        }

        let (product, owner) = lock_product(tx, version).await?;
        if actor == owner {
            return Err(Error::Forbidden);
        }
        if lock_version(tx, version).await? != "pending_review" {
            return Err(Error::Conflict);
        }

        match decision {
            Review::Approve | Review::Offer => {
                let free: bool =
                    sqlx::query_scalar("SELECT delivery = $2 FROM market.versions WHERE id = $1")
                        .bind(version)
                        .bind(if matches!(decision, Review::Offer) {
                            "entitled"
                        } else {
                            "free"
                        })
                        .fetch_one(&mut **tx)
                        .await?;
                if !free {
                    return Err(Error::Conflict);
                }

                let prior: Option<Uuid> = sqlx::query_scalar(
                    "UPDATE market.versions SET state = 'revoked', reason = 'Заменена новой версией.'
             WHERE product_id = $1 AND state IN ('published','offered') RETURNING id",
                ).bind(product).fetch_optional(&mut **tx).await?;
                if let Some(prior) = prior {
                    event(tx, prior, actor, "replaced", "Заменена новой версией.").await?;
                }
                sqlx::query("UPDATE market.versions SET state = CASE delivery WHEN 'free' THEN 'published' ELSE 'offered' END, reason = '', published_at = now() WHERE id = $1")
                    .bind(version).execute(&mut **tx).await?;
                sqlx::query("UPDATE market.products p SET title=n.title,description=n.description,category=n.category FROM market.version_notes n WHERE n.version_id=$1 AND p.id=$2")
                    .bind(version).bind(product).execute(&mut **tx).await?;
                event(tx, version, actor, "approved", note).await?;
            }
            Review::Reject => {
                sqlx::query(
                    "UPDATE market.versions SET state = 'rejected', reason = $2 WHERE id = $1",
                )
                .bind(version)
                .bind(note)
                .execute(&mut **tx)
                .await?;
                event(tx, version, actor, "rejected", note).await?;
            }
        }

        Ok(())
    }

    pub async fn revoke(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor: Uuid,
        version: Uuid,
        note: &str,
    ) -> Result<Uuid, Error> {
        let note = reason(note)?;
        let (product, owner) = lock_product(tx, version).await?;
        if owner != actor {
            return Err(Error::NotFound);
        }
        if !matches!(
            lock_version(tx, version).await?.as_str(),
            "published" | "offered"
        ) {
            return Err(Error::Conflict);
        }
        sqlx::query("UPDATE market.versions SET state = 'revoked', reason = $2 WHERE id = $1")
            .bind(version)
            .bind(note)
            .execute(&mut **tx)
            .await?;
        event(tx, version, actor, "revoked", note).await?;
        Ok(product)
    }
}

fn reason(value: &str) -> Result<&str, Error> {
    let value = value.trim();
    if !(1..=500).contains(&value.chars().count()) || value.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "Укажите причину длиной от 1 до 500 символов.",
        ));
    }
    Ok(value)
}

// Сначала блокируется ресурс, затем версия. Публикация и отзыв сериализуются.
async fn lock_product(
    tx: &mut Transaction<'_, Postgres>,
    version: Uuid,
) -> Result<(Uuid, Uuid), Error> {
    sqlx::query_as(
        "SELECT p.id, p.owner_id FROM market.products p JOIN market.versions v ON v.product_id = p.id
             WHERE v.id = $1 FOR UPDATE OF p",
    ).bind(version).fetch_optional(&mut **tx).await?.ok_or(Error::NotFound)
}

async fn lock_version(tx: &mut Transaction<'_, Postgres>, version: Uuid) -> Result<String, Error> {
    Ok(
        sqlx::query_scalar("SELECT state FROM market.versions WHERE id = $1 FOR UPDATE")
            .bind(version)
            .fetch_one(&mut **tx)
            .await?,
    )
}

async fn event(
    tx: &mut Transaction<'_, Postgres>,
    version: Uuid,
    actor: Uuid,
    action: &str,
    note: &str,
) -> Result<(), Error> {
    sqlx::query("INSERT INTO market.publication_events (id, version_id, actor_id, action, reason) VALUES ($1, $2, $3, $4, $5)")
        .bind(Uuid::now_v7()).bind(version).bind(actor).bind(action).bind(note)
        .execute(&mut **tx).await?;
    Ok(())
}
