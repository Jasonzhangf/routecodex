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
use axum::routing::get;
use axum::Router;

pub fn build_router(state: AppState) -> Router {
    Router::new()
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
        .merge(reload::routes())
        .route("/styles.css", get(static_serve))
        .route("/styles/tokens.css", get(static_serve))
        .route("/styles/shell.css", get(static_serve))
        .route("/styles/components.css", get(static_serve))
        .route("/styles/responsive-cards.css", get(static_serve))
        .route("/styles/views/usage.css", get(static_serve))
        .route("/styles/views/routes.css", get(static_serve))
        .route("/styles/views/providers.css", get(static_serve))
        .route("/styles/views/deploy.css", get(static_serve))
        .route("/vendor/ambient.css", get(static_serve))
        .route("/app.js", get(static_serve))
        .route("/app.embedded.txt", get(static_serve))
        .route("/app/core.js", get(static_serve))
        .route("/app/shell.js", get(static_serve))
        .route("/app/charts.js", get(static_serve))
        .route("/app/drawer.js", get(static_serve))
        .route("/app/form.js", get(static_serve))
        .route("/app/probe.js", get(static_serve))
        .route("/app/views/dashboard.js", get(static_serve))
        .route("/app/views/usage.js", get(static_serve))
        .route("/app/views/usage/index.js", get(static_serve))
        .route("/app/views/usage/context.js", get(static_serve))
        .route("/app/views/usage/state-filter.js", get(static_serve))
        .route("/app/views/usage/cooldown-view.js", get(static_serve))
        .route("/app/views/usage/stats-view.js", get(static_serve))
        .route("/app/views/usage/attempt-modal.js", get(static_serve))
        .route("/app/views/usage/requests-view.js", get(static_serve))
        .route("/app/views/providers.js", get(static_serve))
        .route("/app/views/providers/index.js", get(static_serve))
        .route("/app/views/providers/context.js", get(static_serve))
        .route("/app/views/providers/inventory.js", get(static_serve))
        .route("/app/views/providers/wizard.js", get(static_serve))
        .route("/app/views/providers/patrol.js", get(static_serve))
        .route("/app/views/providers/bulk-import.js", get(static_serve))
        .route("/app/views/provider-models.js", get(static_serve))
        .route("/app/views/provider-model-api.js", get(static_serve))
        .route(
            "/app/views/provider-model-capabilities.js",
            get(static_serve),
        )
        .route("/app/views/provider-model-dialog.js", get(static_serve))
        .route("/app/views/provider-model-picker.js", get(static_serve))
        .route("/app/views/routes.js", get(static_serve))
        .route("/app/views/deploy.js", get(static_serve))
        .route("/index.html", get(static_serve))
        .route("/routes.html", get(static_serve))
        .route("/providers.html", get(static_serve))
        .route("/requests.html", get(static_serve))
        .route("/deploy.html", get(static_serve))
        .route("/", get(static_serve))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::require_admin,
        ))
        .with_state(state)
}

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::Response;

async fn static_serve(State(state): State<AppState>, uri: axum::http::Uri) -> Response {
    let path = uri.path();
    let relative = path.trim_start_matches('/');
    if relative.starts_with("api/") {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("not found"))
            .expect("response");
    }
    let (content, content_type) = match relative {
        "" | "index.html" => (crate::STATIC_INDEX_HTML, "text/html; charset=utf-8"),
        "routes.html" => (crate::STATIC_ROUTES_HTML, "text/html; charset=utf-8"),
        "providers.html" => (crate::STATIC_PROVIDERS_HTML, "text/html; charset=utf-8"),
        "requests.html" => (crate::STATIC_REQUESTS_HTML, "text/html; charset=utf-8"),
        "deploy.html" => (crate::STATIC_DEPLOY_HTML, "text/html; charset=utf-8"),
        "app.js" => (crate::STATIC_APP_JS, "text/javascript; charset=utf-8"),
        "app.embedded.txt" => (crate::STATIC_APP_JS, "text/javascript; charset=utf-8"),
        "styles.css" => (crate::STATIC_STYLE_CSS, "text/css; charset=utf-8"),
        "styles/tokens.css" => (crate::STATIC_STYLE_TOKENS_CSS, "text/css; charset=utf-8"),
        "styles/shell.css" => (crate::STATIC_STYLE_SHELL_CSS, "text/css; charset=utf-8"),
        "styles/components.css" => (
            crate::STATIC_STYLE_COMPONENTS_CSS,
            "text/css; charset=utf-8",
        ),
        "styles/responsive-cards.css" => (
            crate::STATIC_STYLE_RESPONSIVE_CARDS_CSS,
            "text/css; charset=utf-8",
        ),
        "styles/views/usage.css" => (
            crate::STATIC_STYLE_VIEW_USAGE_CSS,
            "text/css; charset=utf-8",
        ),
        "styles/views/routes.css" => (
            crate::STATIC_STYLE_VIEW_ROUTES_CSS,
            "text/css; charset=utf-8",
        ),
        "styles/views/providers.css" => (
            crate::STATIC_STYLE_VIEW_PROVIDERS_CSS,
            "text/css; charset=utf-8",
        ),
        "styles/views/deploy.css" => (
            crate::STATIC_STYLE_VIEW_DEPLOY_CSS,
            "text/css; charset=utf-8",
        ),
        "vendor/ambient.css" => (crate::STATIC_VENDOR_AMBIENT_CSS, "text/css; charset=utf-8"),
        "app/core.js" => (crate::STATIC_APP_CORE_JS, "text/javascript; charset=utf-8"),
        "app/shell.js" => (crate::STATIC_APP_SHELL_JS, "text/javascript; charset=utf-8"),
        "app/charts.js" => (
            crate::STATIC_APP_CHARTS_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/drawer.js" => (
            crate::STATIC_APP_DRAWER_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/form.js" => (crate::STATIC_APP_FORM_JS, "text/javascript; charset=utf-8"),
        "app/probe.js" => (crate::STATIC_APP_PROBE_JS, "text/javascript; charset=utf-8"),
        "app/views/dashboard.js" => (
            crate::STATIC_VIEW_DASHBOARD_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage.js" => (
            crate::STATIC_VIEW_USAGE_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/index.js" => (
            crate::STATIC_VIEW_USAGE_INDEX_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/context.js" => (
            crate::STATIC_VIEW_USAGE_CONTEXT_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/state-filter.js" => (
            crate::STATIC_VIEW_USAGE_STATE_FILTER_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/cooldown-view.js" => (
            crate::STATIC_VIEW_USAGE_COOLDOWN_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/stats-view.js" => (
            crate::STATIC_VIEW_USAGE_STATS_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/attempt-modal.js" => (
            crate::STATIC_VIEW_USAGE_ATTEMPT_MODAL_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/usage/requests-view.js" => (
            crate::STATIC_VIEW_USAGE_REQUESTS_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers.js" => (
            crate::STATIC_VIEW_PROVIDERS_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers/index.js" => (
            crate::STATIC_VIEW_PROVIDERS_INDEX_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers/context.js" => (
            crate::STATIC_VIEW_PROVIDERS_CONTEXT_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers/inventory.js" => (
            crate::STATIC_VIEW_PROVIDERS_INVENTORY_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers/wizard.js" => (
            crate::STATIC_VIEW_PROVIDERS_WIZARD_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers/patrol.js" => (
            crate::STATIC_VIEW_PROVIDERS_PATROL_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/providers/bulk-import.js" => (
            crate::STATIC_VIEW_PROVIDERS_BULK_IMPORT_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/provider-models.js" => (
            crate::STATIC_VIEW_PROVIDER_MODELS_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/provider-model-api.js" => (
            crate::STATIC_VIEW_PROVIDER_MODEL_API_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/provider-model-capabilities.js" => (
            crate::STATIC_VIEW_PROVIDER_MODEL_CAPABILITIES_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/provider-model-dialog.js" => (
            crate::STATIC_VIEW_PROVIDER_MODEL_DIALOG_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/provider-model-picker.js" => (
            crate::STATIC_VIEW_PROVIDER_MODEL_PICKER_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/routes.js" => (
            crate::STATIC_VIEW_ROUTES_JS,
            "text/javascript; charset=utf-8",
        ),
        "app/views/deploy.js" => (
            crate::STATIC_VIEW_DEPLOY_JS,
            "text/javascript; charset=utf-8",
        ),
        _ => {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::from("not found"))
                .expect("response");
        }
    };
    let _ = &state;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(content))
        .expect("response")
}
