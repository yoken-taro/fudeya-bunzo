//! 筆屋文蔵サイトのお問い合わせ API
//!
//! Cloudflare Tunnel（cloudflared）からだけ届くよう、127.0.0.1 で待ち受ける。

mod config;
mod contact;
mod mail;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderValue, Method, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower_http::{
    cors::CorsLayer, limit::RequestBodyLimitLayer, timeout::TimeoutLayer, trace::TraceLayer,
};

use config::Config;
use contact::RateLimiter;
use mail::{Inquiry, Mailer};

#[derive(Clone)]
pub struct AppState {
    cfg: Arc<Config>,
    db: PgPool,
    mailer: Arc<Mailer>,
    http: reqwest::Client,
    limiter: RateLimiter,
}

/// 再送する最大回数
const MAX_ATTEMPTS: i32 = 5;
/// 受付内容を保存しておく期間（日）
const RETENTION_DAYS: i32 = 365;

/// メールを送り、結果を DB に記録する
pub async fn deliver(state: &AppState, id: i64, q: &Inquiry) {
    let result = state.mailer.send(q).await;
    let status = if result.is_ok() { "sent" } else { "failed" };
    match &result {
        Ok(()) => tracing::info!(receipt = %q.receipt, "mail sent"),
        Err(e) => tracing::warn!(receipt = %q.receipt, "mail failed: {e}"),
    }
    let updated = sqlx::query(
        "UPDATE contact_messages
            SET mail_status = $2, mail_attempts = mail_attempts + 1,
                mailed_at = CASE WHEN $2 = 'sent' THEN now() ELSE mailed_at END
          WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .execute(&state.db)
    .await;
    if let Err(e) = updated {
        tracing::error!(receipt = %q.receipt, "db update failed: {e}");
    }
}

type PendingRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
);

/// 10分ごとに、送れなかったメールを送り直し、保存期間を過ぎた受付内容を消す
async fn housekeeping(state: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(600));
    loop {
        tick.tick().await;
        let rows: Result<Vec<PendingRow>, _> = sqlx::query_as(
            "SELECT id, receipt, kind, name, email, message,
                    to_char(created_at AT TIME ZONE 'Asia/Tokyo', 'YYYY-MM-DD HH24:MI')
               FROM contact_messages
              WHERE mail_status IN ('pending', 'failed')
                AND mail_attempts < $1
                AND created_at < now() - interval '5 minutes'
              ORDER BY id LIMIT 20",
        )
        .bind(MAX_ATTEMPTS)
        .fetch_all(&state.db)
        .await;
        match rows {
            Ok(rows) => {
                for (id, receipt, kind, name, email, message, received_at) in rows {
                    let q = Inquiry {
                        receipt,
                        kind,
                        name,
                        email,
                        message,
                        received_at,
                    };
                    deliver(&state, id, &q).await;
                }
            }
            Err(e) => tracing::error!("retry query failed: {e}"),
        }
        if let Err(e) = sqlx::query(
            "DELETE FROM contact_messages WHERE created_at < now() - make_interval(days => $1)",
        )
        .bind(RETENTION_DAYS)
        .execute(&state.db)
        .await
        {
            tracing::error!("retention delete failed: {e}");
        }
    }
}

/// 死活確認用。内部の構成や秘密情報は返さない。
async fn health() -> &'static str {
    "ok"
}

async fn status(State(state): State<AppState>) -> impl IntoResponse {
    if sqlx::query("SELECT 1").execute(&state.db).await.is_ok() {
        (StatusCode::OK, Json(json!({ "status": "ok" })))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "unavailable" })),
        )
    }
}

async fn not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "ok": false, "error": "not_found" })),
    )
}

/// systemd の停止（SIGTERM）と Ctrl+C で、処理中のリクエストを終えてから止まる
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_target(false)
        .without_time()
        .with_ansi(false)
        .init();
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("install rustls crypto provider");

    let cfg = Config::from_env().unwrap_or_else(|e| {
        tracing::error!("{e}");
        std::process::exit(1);
    });

    let db = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&cfg.database_url)
        .await
        .expect("connect to database");
    sqlx::migrate!().run(&db).await.expect("run migrations");

    let mailer = Mailer::new(&cfg).expect("mailer config");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");

    let origins: Vec<HeaderValue> = cfg
        .allowed_origins
        .iter()
        .map(|o| {
            o.parse()
                .expect("ALLOWED_ORIGINS contains an invalid value")
        })
        .collect();
    // CORS は「他のサイトのページから、ブラウザ経由で使わせない」ための設定。認証の代わりではない。
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::CONTENT_TYPE])
        .max_age(Duration::from_secs(600));

    let bind = cfg.bind_addr.clone();
    let state = AppState {
        cfg: Arc::new(cfg),
        db,
        mailer: Arc::new(mailer),
        http,
        limiter: RateLimiter::default(),
    };
    tokio::spawn(housekeeping(state.clone()));

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/v1/status", get(status))
        .route("/api/v1/contact", post(contact::post_contact))
        .fallback(not_found)
        .with_state(state)
        .layer(RequestBodyLimitLayer::new(16 * 1024))
        .layer(cors)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(&bind).await.expect("bind");
    tracing::info!("listening on {bind}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server");
}
