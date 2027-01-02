use crate::{
    app::App,
    view::{self, AppError, Shell},
};
use askama::Template;
use axum::{
    Form,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{Redirect, Response},
};
use nexus_foundation::{Cursor, Page, Pagination};
use nexus_money::finance::admin::Payout;
use nexus_people::{
    admin::{self, Account, ChangeError, Event, Role},
    identity::Principal,
};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Default)]
struct Metrics {
    accounts: i64,
    active: i64,
    pending: i64,
    review: i64,
    disputes: i64,
    payouts: i64,
    mismatches: i64,
}

#[derive(Template)]
#[template(path = "pages/administration/overview.html")]
struct Overview {
    shell: Shell,
    metrics: Metrics,
}

pub async fn overview(State(app): State<App>, headers: HeaderMap) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    let roles = admin::lock_roles(&mut tx, user.account_id()).await?;
    let mock = app.mock.is_some();
    if !roles.visible(mock) {
        return Err(AppError::NotFound);
    }
    let mut metrics = Metrics::default();
    if roles.owner {
        (metrics.accounts, metrics.active) = sqlx::query_as(
            "SELECT count(*),count(*) FILTER(WHERE status='active') FROM people.accounts",
        )
        .fetch_one(&mut *tx)
        .await?;
    }
    if roles.moderator {
        (metrics.pending,metrics.review)=sqlx::query_as("SELECT count(*) FILTER(WHERE v.state='quarantine'),count(*) FILTER(WHERE v.state='pending_review')
            FROM market.versions v JOIN market.products p ON p.id=v.product_id WHERE p.owner_id<>$1")
            .bind(user.account_id()).fetch_one(&mut *tx).await?;
    }
    if roles.reviewer && mock {
        metrics.disputes=sqlx::query_scalar("SELECT count(*) FROM market.refunds f JOIN market.orders o ON o.id=f.order_id WHERE f.state NOT IN ('paid','rejected') AND $1 NOT IN (o.buyer,o.seller)")
            .bind(user.account_id()).fetch_one(&mut *tx).await?;
    }
    if roles.finance && mock {
        metrics.payouts = sqlx::query_scalar(
            "SELECT count(*) FROM money.payouts WHERE state IN ('pending','review')",
        )
        .fetch_one(&mut *tx)
        .await?;
        metrics.mismatches =
            sqlx::query_scalar("SELECT count(*) FROM money.reconciliation WHERE NOT matched")
                .fetch_one(&mut *tx)
                .await?;
    }
    let shell = Shell {
        username: Some(user.username.clone()),
        moderator: roles.moderator,
        support_agent: roles.support,
        admin_owner: roles.owner,
        refund_reviewer: mock && roles.reviewer,
        finance_owner: mock && roles.finance,
        library: mock,
        section: "admin",
    };
    tx.commit().await?;
    Ok(view::render(StatusCode::OK, Overview { shell, metrics }))
}

async fn owner_tx<'a>(
    app: &'a App,
    user: &Principal,
) -> Result<Transaction<'a, Postgres>, AppError> {
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    if !admin::lock_owner(&mut tx, user.account_id()).await? {
        return Err(AppError::NotFound);
    }
    Ok(tx)
}

#[derive(Deserialize)]
pub struct Filter {
    #[serde(default)]
    q: String,
    after: Option<Cursor>,
}

#[derive(Template)]
#[template(path = "pages/administration/accounts.html")]
struct Accounts {
    shell: Shell,
    items: Page<Account>,
    query: String,
}

pub async fn accounts(
    State(app): State<App>,
    headers: HeaderMap,
    Query(filter): Query<Filter>,
) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let mut tx = owner_tx(&app, &user).await?;
    let query = filter.q.trim().to_ascii_lowercase();
    if query.len() > 24
        || !query
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err(AppError::Invalid(
            "Поиск по логину: до 24 латинских букв, цифр или подчёркиваний.",
        ));
    }
    let items = admin::accounts(&mut tx, &query, Pagination::from_cursor(filter.after)).await?;
    tx.commit().await?;
    Ok(view::render(
        StatusCode::OK,
        Accounts {
            shell: super::member_shell(&app, &user, "admin-accounts").await?,
            items,
            query,
        },
    ))
}

#[derive(Template)]
#[template(path = "pages/administration/account.html")]
struct Detail {
    shell: Shell,
    item: Account,
    email: String,
    csrf: String,
    permissions: [(&'static str, &'static str, bool); 3],
}

pub async fn account(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, AppError> {
    let (token, user) = super::authenticate(&app, &headers).await?;
    let mut tx = owner_tx(&app, &user).await?;
    let item = admin::account(&mut tx, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let email = admin::email(&mut tx, id).await?;
    let permissions = [
        ("moderator", "Модерация ресурсов", item.moderator),
        ("reviewer", "Рассмотрение споров Mock", item.reviewer),
        ("support", "Работа с обращениями", item.support),
    ];
    tx.commit().await?;
    Ok(view::render(
        StatusCode::OK,
        Detail {
            shell: super::member_shell(&app, &user, "admin-accounts").await?,
            item,
            permissions,
            email,
            csrf: token.csrf(),
        },
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    csrf: String,
    role: String,
    enabled: bool,
    expected: bool,
    reason: String,
    password: String,
}

pub async fn change(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Form(form): Form<Change>,
) -> Result<Redirect, AppError> {
    let user = super::authorize(&app, &headers, &form.csrf).await?;
    // Быстрый отказ до Argon2. Домен проверяет полномочие повторно с блокировкой.
    if !admin::roles(&app.pool, user.account_id()).await?.owner {
        return Err(AppError::NotFound);
    }
    let role = match form.role.as_str() {
        "moderator" => Role::Moderator,
        "reviewer" => Role::Reviewer,
        "support" => Role::Support,
        _ => return Err(AppError::Invalid("Эти полномочия назначаются оператором.")),
    };
    let reason = form.reason.trim();
    if !(1..=500).contains(&reason.chars().count())
        || reason.chars().any(char::is_control)
        || form.expected == form.enabled
    {
        return Err(AppError::Invalid("Укажите основание изменения полномочий."));
    }
    app.people.confirm_password(&user, form.password).await?;
    let mut tx = app.pool.begin().await?;
    admin::lock_changes(&mut tx).await?;
    user.lock(&mut tx).await?;
    admin::change(
        &mut tx,
        Some(user.account_id()),
        id,
        role,
        form.enabled,
        Some(form.expected),
        reason,
    )
    .await
    .map_err(|error| match error {
        ChangeError::Missing | ChangeError::Denied => AppError::NotFound,
        ChangeError::Stale => AppError::AdminConflict,
        ChangeError::Database(error) => error.into(),
    })?;
    tx.commit().await.map_err(|_| AppError::AdminUnknown)?;
    Ok(Redirect::to(&format!("/admin/accounts/{id}")))
}

#[derive(Template)]
#[template(path = "pages/administration/audit.html")]
struct Audit {
    shell: Shell,
    items: Page<Event>,
}

pub async fn audit(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let mut tx = owner_tx(&app, &user).await?;
    let financial = app.mock.is_some() && admin::lock_finance(&mut tx, user.account_id()).await?;
    let items = admin::events(&mut tx, financial, page).await?;
    tx.commit().await?;
    Ok(view::render(
        StatusCode::OK,
        Audit {
            shell: super::member_shell(&app, &user, "admin-audit").await?,
            items,
        },
    ))
}

#[derive(Template)]
#[template(path = "pages/administration/payouts.html")]
struct Payouts {
    shell: Shell,
    items: Page<Payout>,
}

pub async fn payouts(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let mut tx = app.pool.begin().await?;
    user.lock(&mut tx).await?;
    let allowed = admin::lock_finance(&mut tx, user.account_id()).await?;
    sqlx::query("INSERT INTO ops.finance_access(actor,operation,allowed) VALUES($1,'payouts',$2)")
        .bind(user.account_id())
        .bind(allowed)
        .execute(&mut *tx)
        .await?;
    if !allowed {
        tx.commit().await?;
        return Err(AppError::NotFound);
    }
    let items = nexus_money::finance::admin::payouts(&mut tx, page).await?;
    tx.commit().await?;
    Ok(view::render(
        StatusCode::OK,
        Payouts {
            shell: super::member_shell(&app, &user, "admin-payouts").await?,
            items,
        },
    ))
}
