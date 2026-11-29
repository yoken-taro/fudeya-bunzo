use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use crate::{AppState, mail::Inquiry};

const NAME_MAX: usize = 50;
const EMAIL_MAX: usize = 254;
const MESSAGE_MAX: usize = 2000;

#[derive(Deserialize)]
pub struct ContactForm {
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    message: String,
    /// ハニーポット（人には見えない欄。入力があればボット）
    #[serde(default)]
    website: String,
    #[serde(rename = "cf-turnstile-response", default)]
    turnstile: String,
}

fn reply(status: StatusCode, body: serde_json::Value) -> Response {
    (status, Json(body)).into_response()
}

fn error(status: StatusCode, code: &str) -> Response {
    reply(status, json!({ "ok": false, "error": code }))
}

/// 制御文字を含むか（本文だけは改行とタブを許す）
fn has_control(s: &str, allow_newline: bool) -> bool {
    s.chars()
        .any(|c| c.is_control() && !(allow_newline && matches!(c, '\n' | '\r' | '\t')))
}

fn valid_email(s: &str) -> bool {
    if s.len() > EMAIL_MAX || has_control(s, false) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !s
            .chars()
            .any(|c| c.is_whitespace() || "<>,;:\"()[]\\".contains(c))
        && s.matches('@').count() == 1
        && s.parse::<lettre::Address>().is_ok()
}

#[derive(Debug)]
struct Valid {
    kind: String,
    name: Option<String>,
    email: Option<String>,
    message: String,
}

fn validate(f: &ContactForm) -> Result<Valid, Vec<&'static str>> {
    let mut bad = Vec::new();
    let kind = f.kind.trim();
    if !matches!(kind, "opinion" | "request" | "inquiry") {
        bad.push("kind");
    }
    let name = f.name.trim();
    if name.chars().count() > NAME_MAX || has_control(name, false) {
        bad.push("name");
    }
    let email = f.email.trim();
    if !email.is_empty() && !valid_email(email) {
        bad.push("email");
    }
    let message = f.message.trim().replace("\r\n", "\n");
    let len = message.chars().count();
    if len == 0 || len > MESSAGE_MAX || has_control(&message, true) {
        bad.push("message");
    }
    if !bad.is_empty() {
        return Err(bad);
    }
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
    Ok(Valid {
        kind: kind.to_string(),
        name: opt(name),
        email: opt(email),
        message,
    })
}

/// Cloudflare Turnstile のトークンをサーバー側で確認する
async fn verify_turnstile(state: &AppState, token: &str, ip: Option<&str>) -> bool {
    if token.is_empty() || token.len() > 2048 {
        return false;
    }
    #[derive(Deserialize)]
    struct Siteverify {
        success: bool,
        #[serde(default)]
        hostname: String,
    }
    let mut form = vec![
        ("secret", state.cfg.turnstile_secret.as_str()),
        ("response", token),
    ];
    if let Some(ip) = ip {
        form.push(("remoteip", ip));
    }
    let res = state
        .http
        .post("https://challenges.cloudflare.com/turnstile/v0/siteverify")
        .form(&form)
        .send()
        .await;
    match res {
        Ok(r) => match r.json::<Siteverify>().await {
            Ok(v) => v.success && state.cfg.allowed_hostnames.contains(&v.hostname),
            Err(_) => false,
        },
        Err(e) => {
            tracing::warn!("turnstile siteverify failed: {}", e.without_url());
            false
        }
    }
}

/// IPアドレスごとの簡単な送信回数制限（10分に5回まで）。メモリ上だけで持つ。
#[derive(Default, Clone)]
pub struct RateLimiter(Arc<Mutex<HashMap<String, VecDeque<Instant>>>>);

impl RateLimiter {
    const WINDOW: Duration = Duration::from_secs(600);
    const LIMIT: usize = 5;

    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self.0.lock().unwrap();
        if map.len() > 10_000 {
            map.retain(|_, q| q.back().is_some_and(|t| now - *t < Self::WINDOW));
        }
        let q = map.entry(key.to_string()).or_default();
        while q.front().is_some_and(|t| now - *t >= Self::WINDOW) {
            q.pop_front();
        }
        if q.len() >= Self::LIMIT {
            return false;
        }
        q.push_back(now);
        true
    }
}

fn new_receipt() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    id[..8].to_uppercase()
}

pub async fn post_contact(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ContactForm>, JsonRejection>,
) -> Response {
    let Ok(Json(form)) = body else {
        return error(StatusCode::BAD_REQUEST, "bad_request");
    };

    // API には Tunnel 経由でしか届かないので、Cloudflare が付けるヘッダーを信用できる
    let ip = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    if !state.limiter.check(ip.as_deref().unwrap_or("unknown")) {
        return error(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    }

    let valid = match validate(&form) {
        Ok(v) => v,
        Err(fields) => {
            return reply(
                StatusCode::BAD_REQUEST,
                json!({ "ok": false, "error": "invalid", "fields": fields }),
            );
        }
    };

    // ボットには「成功した」ように見せて、何もしない
    if !form.website.is_empty() {
        tracing::info!("honeypot filled; dropped");
        return reply(
            StatusCode::OK,
            json!({ "ok": true, "receipt": new_receipt() }),
        );
    }

    if !verify_turnstile(&state, &form.turnstile, ip.as_deref()).await {
        return error(StatusCode::FORBIDDEN, "turnstile");
    }

    let receipt = new_receipt();
    let row: Result<(i64, String), _> = sqlx::query_as(
        "INSERT INTO contact_messages (receipt, kind, name, email, message)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id, to_char(created_at AT TIME ZONE 'Asia/Tokyo', 'YYYY-MM-DD HH24:MI')",
    )
    .bind(&receipt)
    .bind(&valid.kind)
    .bind(&valid.name)
    .bind(&valid.email)
    .bind(&valid.message)
    .fetch_one(&state.db)
    .await;

    let (id, received_at) = match row {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("db insert failed: {e}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "server");
        }
    };

    let inquiry = Inquiry {
        receipt: receipt.clone(),
        kind: valid.kind,
        name: valid.name,
        email: valid.email,
        message: valid.message,
        received_at,
    };
    crate::deliver(&state, id, &inquiry).await;

    // 保存できていれば、メール送信に失敗しても「受け付けた」と返す（あとで再送する）
    reply(StatusCode::OK, json!({ "ok": true, "receipt": receipt }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(kind: &str, name: &str, email: &str, message: &str) -> ContactForm {
        ContactForm {
            kind: kind.into(),
            name: name.into(),
            email: email.into(),
            message: message.into(),
            website: String::new(),
            turnstile: String::new(),
        }
    }

    #[test]
    fn accepts_normal_input() {
        let v = validate(&form(
            "inquiry",
            "文蔵",
            "a@example.com",
            "こんにちは\r\n2行目",
        ))
        .unwrap();
        assert_eq!(v.message, "こんにちは\n2行目");
        assert!(validate(&form("opinion", "", "", "本文だけ")).is_ok());
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(
            validate(&form("spam", "", "", "x")).unwrap_err(),
            vec!["kind"]
        );
        assert_eq!(
            validate(&form("opinion", "", "", "   ")).unwrap_err(),
            vec!["message"]
        );
        let long = "あ".repeat(MESSAGE_MAX + 1);
        assert_eq!(
            validate(&form("opinion", "", "", &long)).unwrap_err(),
            vec!["message"]
        );
        assert_eq!(
            validate(&form("opinion", &"a".repeat(51), "", "x")).unwrap_err(),
            vec!["name"]
        );
    }

    #[test]
    fn rejects_header_injection() {
        for e in [
            "a@example.com\r\nBcc: x@example.com",
            "a@example.com\nBcc: x@example.com",
            "a b@example.com",
            "a@b@example.com",
            "<a@example.com>",
            "a@example",
            "a@example.com,b@example.com",
        ] {
            assert!(validate(&form("opinion", "", e, "x")).is_err(), "{e:?}");
        }
        assert!(validate(&form("opinion", "名前\r\nBcc: x", "", "x")).is_err());
    }

    #[test]
    fn rate_limit_blocks_sixth_request() {
        let rl = RateLimiter::default();
        for _ in 0..5 {
            assert!(rl.check("1.2.3.4"));
        }
        assert!(!rl.check("1.2.3.4"));
        assert!(rl.check("5.6.7.8"));
    }
}
