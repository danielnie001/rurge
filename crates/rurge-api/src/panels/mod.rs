//! Only these compiled-in, data-free assets are public. All reads and actions
//! still go through the authenticated API, including the very first read.
use axum::http::header;
use axum::response::IntoResponse;

fn asset(mime: &'static str, content: &'static str) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "no-referrer"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
            ),
        ],
        content,
    )
}

pub async fn page() -> impl IntoResponse {
    asset("text/html; charset=utf-8", include_str!("index.html"))
}

pub async fn app() -> impl IntoResponse {
    asset("text/javascript; charset=utf-8", include_str!("app.js"))
}

pub async fn style() -> impl IntoResponse {
    asset("text/css; charset=utf-8", include_str!("style.css"))
}
