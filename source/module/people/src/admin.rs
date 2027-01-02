//! Полномочия управления и закрытые проекции аккаунтов.
use nexus_foundation::{Page, Pagination};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Default, sqlx::FromRow)]
pub struct Roles {
    pub owner: bool,
    pub moderator: bool,
    pub reviewer: bool,
    pub support: bool,
    pub finance: bool,
}

impl Roles {
    pub fn visible(&self, mock: bool) -> bool {
        self.owner || self.moderator || self.support || (mock && (self.reviewer || self.finance))
    }
}

pub async fn roles(pool: &PgPool, actor: Uuid) -> Result<Roles, sqlx::Error> {
    sqlx::query_as(
        "SELECT
        EXISTS(SELECT FROM ops.admin_owners WHERE account_id=$1) AS owner,
        EXISTS(SELECT FROM ops.publication_moderators WHERE account_id=$1) AS moderator,
        EXISTS(SELECT FROM ops.refund_reviewers WHERE account_id=$1) AS reviewer,
        EXISTS(SELECT FROM ops.support_agents WHERE account_id=$1) AS support,
        EXISTS(SELECT FROM ops.finance_owners WHERE account_id=$1) AS finance",
    )
    .bind(actor)
    .fetch_one(pool)
    .await
}

async fn held(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    actor: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(&format!(
        "SELECT account_id FROM ops.{table} WHERE account_id=$1 FOR SHARE"
    ))
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?
    .is_some())
}

pub async fn lock_roles(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
) -> Result<Roles, sqlx::Error> {
    Ok(Roles {
        owner: lock_owner(tx, actor).await?,
        moderator: held(tx, "publication_moderators", actor).await?,
        reviewer: held(tx, "refund_reviewers", actor).await?,
        support: lock_support(tx, actor).await?,
        finance: lock_finance(tx, actor).await?,
    })
}

pub async fn lock_owner(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
) -> Result<bool, sqlx::Error> {
    held(tx, "admin_owners", actor).await
}

pub async fn lock_support(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
) -> Result<bool, sqlx::Error> {
    held(tx, "support_agents", actor).await
}

pub async fn lock_finance(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
) -> Result<bool, sqlx::Error> {
    held(tx, "finance_owners", actor).await
}

#[derive(sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub username: String,
    pub name: String,
    pub status: String,
    pub date: String,
    pub micros: i64,
    pub owner: bool,
    pub moderator: bool,
    pub reviewer: bool,
    pub support: bool,
    pub finance: bool,
}

const ACCOUNTS: &str = "SELECT a.id,u.key AS username,p.display_name AS name,a.status,
    to_char(a.created_at AT TIME ZONE 'UTC','DD.MM.YYYY') AS date,
    (extract(epoch FROM a.created_at)*1000000)::bigint AS micros,
    EXISTS(SELECT FROM ops.admin_owners WHERE account_id=a.id) AS owner,
    EXISTS(SELECT FROM ops.publication_moderators WHERE account_id=a.id) AS moderator,
    EXISTS(SELECT FROM ops.refund_reviewers WHERE account_id=a.id) AS reviewer,
    EXISTS(SELECT FROM ops.support_agents WHERE account_id=a.id) AS support,
    EXISTS(SELECT FROM ops.finance_owners WHERE account_id=a.id) AS finance
    FROM people.accounts a JOIN people.usernames u ON u.account_id=a.id AND u.kind='current'
    JOIN people.profiles p ON p.account_id=a.id";

pub async fn accounts(
    tx: &mut Transaction<'_, Postgres>,
    query: &str,
    page: Pagination,
) -> Result<Page<Account>, sqlx::Error> {
    let (at, id, limit) = page.bounds();
    let rows=sqlx::query_as::<_,Account>(&format!("{ACCOUNTS} WHERE strpos(u.key,$1)>0
        AND ($2::bigint IS NULL OR (a.created_at,a.id)<(TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
        ORDER BY a.created_at DESC,a.id DESC LIMIT $4"))
        .bind(query).bind(at).bind(id).bind(limit).fetch_all(&mut **tx).await?;
    Ok(Page::from_rows(rows, |entry| {
        let (at, id) = (entry.micros, entry.id);
        (entry, at, id)
    }))
}

pub async fn account(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as(&format!("{ACCOUNTS} WHERE a.id=$1"))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
}

pub async fn email(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT email_delivery FROM people.accounts WHERE id=$1")
        .bind(id)
        .fetch_one(&mut **tx)
        .await
}

#[derive(Clone, Copy)]
pub enum Role {
    Owner,
    Moderator,
    Reviewer,
    Support,
}

impl Role {
    fn table(self) -> &'static str {
        match self {
            Self::Owner => "admin_owners",
            Self::Moderator => "publication_moderators",
            Self::Reviewer => "refund_reviewers",
            Self::Support => "support_agents",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Moderator => "moderator",
            Self::Reviewer => "reviewer",
            Self::Support => "support",
        }
    }
}

#[derive(Debug)]
pub enum ChangeError {
    Missing,
    Stale,
    Denied,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for ChangeError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

// Блокировка до чтения сеанса исключает обратный порядок захвата аккаунтов.
pub async fn lock_changes(tx: &mut Transaction<'_, Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(761028,57)")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn change(
    tx: &mut Transaction<'_, Postgres>,
    actor: Option<Uuid>,
    target: Uuid,
    role: Role,
    enabled: bool,
    expected: Option<bool>,
    reason: &str,
) -> Result<(), ChangeError> {
    if let Some(actor) = actor
        && (matches!(role, Role::Owner) || !lock_owner(tx, actor).await?)
    {
        return Err(ChangeError::Denied);
    }
    let active =
        sqlx::query("SELECT id FROM people.accounts WHERE id=$1 AND status='active' FOR SHARE")
            .bind(target)
            .fetch_optional(&mut **tx)
            .await?
            .is_some();
    if !active {
        return Err(ChangeError::Missing);
    }
    let table = role.table();
    let present = held(tx, table, target).await?;
    if expected.is_some_and(|value| value != present) {
        return Err(ChangeError::Stale);
    }
    if present == enabled {
        return Ok(());
    }
    let statement = if enabled {
        format!("INSERT INTO ops.{table}(account_id) VALUES($1)")
    } else {
        format!("DELETE FROM ops.{table} WHERE account_id=$1")
    };
    sqlx::query(&statement)
        .bind(target)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO ops.role_events(id,actor,target,role,enabled,reason) VALUES($1,$2,$3,$4,$5,$6)")
        .bind(Uuid::now_v7()).bind(actor).bind(target).bind(role.key()).bind(enabled).bind(reason).execute(&mut **tx).await?;
    Ok(())
}

pub async fn bootstrap(
    pool: &PgPool,
    username: &str,
    role: Role,
    enabled: bool,
) -> Result<(), ChangeError> {
    let mut tx = pool.begin().await?;
    lock_changes(&mut tx).await?;
    let id = sqlx::query_scalar(
        "SELECT account_id FROM people.usernames WHERE key=$1 AND kind='current'",
    )
    .bind(username.trim().to_ascii_lowercase())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ChangeError::Missing)?;
    change(
        &mut tx,
        None,
        id,
        role,
        enabled,
        None,
        "Локальная команда оператора",
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
pub struct Event {
    pub id: Uuid,
    pub actor: String,
    pub kind: String,
    pub action: String,
    pub target: String,
    pub reason: String,
    pub date: String,
    pub micros: i64,
}

impl Event {
    pub fn label(&self) -> &str {
        match self.action.as_str() {
            "owner:grant" => "Назначение владельца",
            "owner:revoke" => "Отзыв владельца",
            "moderator:grant" => "Назначение модератора",
            "moderator:revoke" => "Отзыв модератора",
            "reviewer:grant" => "Назначение по спорам",
            "reviewer:revoke" => "Отзыв права по спорам",
            "support:grant" => "Назначение сотрудника поддержки",
            "support:revoke" => "Отзыв права поддержки",
            "approved" => "Одобрение версии",
            "rejected" => "Отклонение",
            "revoked" => "Отзыв версии",
            "replaced" => "Замена версии",
            "view:true" => "Просмотр сверки",
            "export:true" => "Экспорт сверки",
            "view:false" => "Отказ просмотра",
            "export:false" => "Отказ экспорта",
            "payouts:true" => "Просмотр выплат",
            "payouts:false" => "Отказ просмотра выплат",
            "correction" => "Компенсация недоплаты",
            _ => &self.action,
        }
    }
}

pub async fn events(
    tx: &mut Transaction<'_, Postgres>,
    finance: bool,
    page: Pagination,
) -> Result<Page<Event>, sqlx::Error> {
    let (at, id, limit) = page.bounds();
    let rows=sqlx::query_as::<_,Event>("WITH events AS (
        SELECT id,actor,'Права'::text AS kind,role||CASE WHEN enabled THEN ':grant' ELSE ':revoke' END AS action,
          coalesce((SELECT key FROM people.usernames WHERE account_id=e.target AND kind='current'),target::text) AS target,reason,recorded_at AS at
        FROM ops.role_events e
        UNION ALL SELECT id,actor_id,'Публикация',action,version_id::text,reason,happened_at FROM market.publication_events
        UNION ALL SELECT md5('refund:'||id::text)::uuid,actor,'Спор Mock',action,refund_id::text,reason,recorded_at FROM ops.refund_events WHERE $1
        UNION ALL SELECT md5('finance:'||id::text)::uuid,actor,'Финансы Mock',operation||':'||allowed::text,
          CASE WHEN operation='payouts' THEN 'Выплаты' ELSE 'Сверка' END,'',recorded_at FROM ops.finance_access WHERE $1
        UNION ALL SELECT id,actor,'Выплата Mock','correction',order_id::text,reason,recorded_at FROM money.corrections WHERE $1
      )
      SELECT e.id,coalesce(u.key,'Локальный оператор') AS actor,e.kind,e.action,e.target,e.reason,
        to_char(e.at AT TIME ZONE 'UTC','DD.MM.YYYY HH24:MI:SS') AS date,(extract(epoch FROM e.at)*1000000)::bigint AS micros
      FROM events e LEFT JOIN people.usernames u ON u.account_id=e.actor AND u.kind='current'
      WHERE ($2::bigint IS NULL OR (e.at,e.id)<(TIMESTAMPTZ 'epoch'+$2::bigint*interval '1 microsecond',$3::uuid))
      ORDER BY e.at DESC,e.id DESC LIMIT $4")
      .bind(finance).bind(at).bind(id).bind(limit).fetch_all(&mut **tx).await?;
    Ok(Page::from_rows(rows, |event| {
        let (at, id) = (event.micros, event.id);
        (event, at, id)
    }))
}
