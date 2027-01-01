use crate::{
    app::App,
    view::{self, AppError, Shell},
};
use askama::Template;
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use nexus_foundation::{Page, Pagination};
use nexus_market::commerce::buyer::{self, BuyerOrder, BuyerStats, LibraryItem};

#[derive(Template)]
#[template(path = "pages/workspace/library.html")]
struct Library {
    shell: Shell,
    stats: BuyerStats,
    items: Page<LibraryItem>,
}

pub async fn library(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let owner = user.account_id();
    Ok(view::render(
        StatusCode::OK,
        Library {
            shell: super::member_shell(&app, &user, "library").await?,
            stats: buyer::stats(&app.pool, owner).await?,
            items: buyer::library(&app.pool, owner, page).await?,
        },
    ))
}

#[derive(Template)]
#[template(path = "pages/workspace/orders.html")]
struct Orders {
    shell: Shell,
    stats: BuyerStats,
    items: Page<BuyerOrder>,
}
pub async fn orders(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (_, user) = super::authenticate(&app, &headers).await?;
    let owner = user.account_id();
    Ok(view::render(
        StatusCode::OK,
        Orders {
            shell: super::member_shell(&app, &user, "orders").await?,
            stats: buyer::stats(&app.pool, owner).await?,
            items: buyer::orders(&app.pool, owner, page).await?,
        },
    ))
}
