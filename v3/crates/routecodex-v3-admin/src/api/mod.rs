// feature_id: v3.admin_api
pub mod dashboard;
pub mod deploy;
pub mod flight_records;
pub mod observability;
pub mod providers;
pub mod reload;
pub mod routes;
pub mod timeseries;

use crate::AppState;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;

type AdminStaticAssetRow = (&'static str, &'static str, &'static str);

/// Single source of truth for browser-served WebUI assets.
///
/// Each row registers both the admin-router GET route and the exact response
/// body/content-type served for that path. Keeping them in one table makes the
/// router and response projection share one allowlist: there is no `ServeDir`,
/// no wildcard and no second match arm that can drift from route registration.
// @table:decisions object=AdminStaticAsset module=admin-api
const ADMIN_STATIC_ASSETS: &[AdminStaticAssetRow] = &[
    ("/", crate::STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    (
        "/index.html",
        crate::STATIC_INDEX_HTML,
        "text/html; charset=utf-8",
    ),
    (
        "/routes.html",
        crate::STATIC_ROUTES_HTML,
        "text/html; charset=utf-8",
    ),
    (
        "/providers.html",
        crate::STATIC_PROVIDERS_HTML,
        "text/html; charset=utf-8",
    ),
    (
        "/requests.html",
        crate::STATIC_REQUESTS_HTML,
        "text/html; charset=utf-8",
    ),
    (
        "/deploy.html",
        crate::STATIC_DEPLOY_HTML,
        "text/html; charset=utf-8",
    ),
    (
        "/app.js",
        crate::STATIC_APP_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app.embedded.txt",
        crate::STATIC_APP_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/styles.css",
        crate::STATIC_STYLE_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/tokens.css",
        crate::STATIC_STYLE_TOKENS_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/shell.css",
        crate::STATIC_STYLE_SHELL_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/components.css",
        crate::STATIC_STYLE_COMPONENTS_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/responsive-cards.css",
        crate::STATIC_STYLE_RESPONSIVE_CARDS_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/views/usage.css",
        crate::STATIC_STYLE_VIEW_USAGE_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/views/routes.css",
        crate::STATIC_STYLE_VIEW_ROUTES_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/views/providers.css",
        crate::STATIC_STYLE_VIEW_PROVIDERS_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/styles/views/deploy.css",
        crate::STATIC_STYLE_VIEW_DEPLOY_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/vendor/ambient.css",
        crate::STATIC_VENDOR_AMBIENT_CSS,
        "text/css; charset=utf-8",
    ),
    (
        "/app/core.js",
        crate::STATIC_APP_CORE_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/shell.js",
        crate::STATIC_APP_SHELL_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/charts.js",
        crate::STATIC_APP_CHARTS_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/drawer.js",
        crate::STATIC_APP_DRAWER_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/form.js",
        crate::STATIC_APP_FORM_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/probe.js",
        crate::STATIC_APP_PROBE_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/dashboard.js",
        crate::STATIC_VIEW_DASHBOARD_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage.js",
        crate::STATIC_VIEW_USAGE_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/index.js",
        crate::STATIC_VIEW_USAGE_INDEX_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/context.js",
        crate::STATIC_VIEW_USAGE_CONTEXT_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/state-filter.js",
        crate::STATIC_VIEW_USAGE_STATE_FILTER_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/cooldown-view.js",
        crate::STATIC_VIEW_USAGE_COOLDOWN_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/stats-view.js",
        crate::STATIC_VIEW_USAGE_STATS_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/attempt-modal.js",
        crate::STATIC_VIEW_USAGE_ATTEMPT_MODAL_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/usage/requests-view.js",
        crate::STATIC_VIEW_USAGE_REQUESTS_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers.js",
        crate::STATIC_VIEW_PROVIDERS_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers/index.js",
        crate::STATIC_VIEW_PROVIDERS_INDEX_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers/context.js",
        crate::STATIC_VIEW_PROVIDERS_CONTEXT_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers/inventory.js",
        crate::STATIC_VIEW_PROVIDERS_INVENTORY_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers/wizard.js",
        crate::STATIC_VIEW_PROVIDERS_WIZARD_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers/patrol.js",
        crate::STATIC_VIEW_PROVIDERS_PATROL_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/providers/bulk-import.js",
        crate::STATIC_VIEW_PROVIDERS_BULK_IMPORT_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/provider-models.js",
        crate::STATIC_VIEW_PROVIDER_MODELS_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/provider-model-api.js",
        crate::STATIC_VIEW_PROVIDER_MODEL_API_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/provider-model-capabilities.js",
        crate::STATIC_VIEW_PROVIDER_MODEL_CAPABILITIES_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/provider-model-dialog.js",
        crate::STATIC_VIEW_PROVIDER_MODEL_DIALOG_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/provider-model-picker.js",
        crate::STATIC_VIEW_PROVIDER_MODEL_PICKER_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/routes.js",
        crate::STATIC_VIEW_ROUTES_JS,
        "text/javascript; charset=utf-8",
    ),
    (
        "/app/views/deploy.js",
        crate::STATIC_VIEW_DEPLOY_JS,
        "text/javascript; charset=utf-8",
    ),
];

pub fn build_router(state: AppState) -> Router {
    let mut router = Router::new()
        .merge(dashboard::routes())
        .merge(observability::routes())
        .merge(flight_records::routes())
        .merge(routes::routes())
        .merge(providers::routes())
        .merge(crate::provider_onboarding::routes())
        .merge(crate::provider_models::routes())
        .merge(crate::provider_probe::routes())
        .merge(crate::provider_patrol::routes())
        .merge(deploy::routes())
        .merge(reload::routes());
    for &(path, _, _) in routecodex_v3_fsm::matching(ADMIN_STATIC_ASSETS, |_| true) {
        router = router.route(path, get(static_serve));
    }
    router
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::require_admin,
        ))
        .with_state(state)
}

fn admin_static_asset(path: &str) -> Option<(&'static str, &'static str)> {
    routecodex_v3_fsm::select(ADMIN_STATIC_ASSETS, |(row_path, _, _)| *row_path == path)
        .map(|(_, content, content_type)| (*content, *content_type))
}

async fn static_serve(State(state): State<AppState>, uri: axum::http::Uri) -> Response {
    let path = uri.path();
    let relative = path.trim_start_matches('/');
    if relative.starts_with("api/") {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("not found"))
            .expect("response");
    }
    let Some((content, content_type)) = admin_static_asset(path) else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("not found"))
            .expect("response");
    };
    let _ = &state;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(content))
        .expect("response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn admin_static_asset_table_is_unique_and_fail_closed() {
        let paths = ADMIN_STATIC_ASSETS
            .iter()
            .map(|(path, _, _)| *path)
            .collect::<Vec<_>>();
        let unique = paths.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(paths.len(), unique.len(), "duplicate static asset path");
        assert!(unique.contains("/"));
        assert!(unique.contains("/index.html"));
        for (path, body, content_type) in ADMIN_STATIC_ASSETS {
            assert!(path.starts_with('/'), "asset path must be absolute: {path}");
            assert!(!body.is_empty(), "asset body must not be empty: {path}");
            assert!(
                !content_type.is_empty(),
                "asset content type must not be empty: {path}"
            );
        }
        assert_eq!(
            admin_static_asset("/app.js"),
            Some((crate::STATIC_APP_JS, "text/javascript; charset=utf-8"))
        );
        assert_eq!(admin_static_asset("/missing.js"), None);
    }
}
