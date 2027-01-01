use super::{authenticate, authorize, member_shell};
use crate::{
    app::App,
    payments::Mock,
    view::{self, AppError, Shell},
};
use askama::Template;
use axum::{
    Form,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use nexus_foundation::{Page, Pagination};
use nexus_market::commerce::{
    self, LICENSE,
    buyer::{self, BuyerOrder, Refund},
};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Template)]
#[template(path = "pages/marketplace/offers.html")]
struct Offers {
    shell: Shell,
    csrf: String,
    items: Vec<(commerce::Offer, Uuid)>,
    bps: u16,
    license: &'static str,
}

#[derive(Deserialize)]
pub struct OfferQuery {
    version: Option<Uuid>,
}

pub async fn offers(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<OfferQuery>,
) -> Result<Response, AppError> {
    let (token, user) = authenticate(&app, &headers).await?;
    let items = commerce::offers(&app.pool, user.account_id(), query.version)
        .await?
        .into_iter()
        .map(|offer| (offer, Uuid::now_v7()))
        .collect();
    Ok(view::render(
        StatusCode::OK,
        Offers {
            shell: member_shell(&app, &user, "market").await?,
            csrf: token.csrf(),
            items,
            bps: app.mock.ok_or(AppError::NotFound)?.bps,
            license: LICENSE,
        },
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Purchase {
    csrf: String,
    client_key: Uuid,
    version: Uuid,
    bps: i32,
    accept: String,
}

pub async fn buy(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Purchase>,
) -> Result<Response, AppError> {
    let mock = app.mock.ok_or(AppError::NotFound)?;
    let user = authorize(&app, &headers, &form.csrf).await?;
    if form.accept != LICENSE {
        return Err(AppError::Invalid("Подтвердите условия тестовой лицензии."));
    }
    let mut tx = app.pool.begin().await.map_err(|_| AppError::Store)?;
    user.lock(&mut tx).await?;
    if super::payouts::mode(&mut tx).await? != "normal" {
        return Err(AppError::PaymentUnknown);
    }
    let id = commerce::reserve(
        &mut tx,
        user.account_id(),
        form.client_key,
        form.version,
        form.bps,
        mock.bps,
    )
    .await
    .map_err(|error| match error {
        nexus_market::resources::Error::Conflict => AppError::CheckoutConflict,
        other => other.into(),
    })?;
    tx.commit().await.map_err(|_| AppError::PaymentUnknown)?;
    let order = commerce::owned(&app.pool, user.account_id(), id).await?;
    let path = format!("/cabinet/orders/{id}");
    if Mock::lookup(&app.pool, &order).await?.is_none() && mock.submit(&app.pool, &order).await? {
        return Ok(view::render(
            StatusCode::GATEWAY_TIMEOUT,
            Receipt {
                csrf: String::new(),
                key: Uuid::now_v7(),
                claims: Page {
                    items: vec![],
                    next: None,
                },
                shell: member_shell(&app, &user, "orders").await?,
                order: buyer::order(&app.pool, user.account_id(), id).await?,
                timeout: true,
            },
        ));
    }
    if order.license == LICENSE
        && let Some((event, true)) = Mock::lookup(&app.pool, &order).await?
    {
        crate::flows::complete_order::apply(&app.pool, event).await?;
    }
    Ok(Redirect::to(&path).into_response())
}

#[derive(Template)]
#[template(path = "pages/marketplace/order.html")]
struct Receipt {
    csrf: String,
    key: Uuid,
    claims: Page<Refund>,
    shell: Shell,
    order: BuyerOrder,
    timeout: bool,
}

pub async fn order(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<Pagination>,
) -> Result<Response, AppError> {
    let (token, user) = authenticate(&app, &headers).await?;
    let order = buyer::order(&app.pool, user.account_id(), id).await?;
    let claims = buyer::refunds(&app.pool, user.account_id(), id, page).await?;
    Ok(view::render(
        StatusCode::OK,
        Receipt {
            csrf: token.csrf(),
            key: Uuid::now_v7(),
            claims,
            shell: member_shell(&app, &user, "orders").await?,
            order,
            timeout: false,
        },
    ))
}
