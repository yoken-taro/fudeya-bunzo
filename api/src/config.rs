use std::env;

/// 設定はすべて環境変数から読む（秘密情報・宛先アドレスをコードに書かないため）。
pub struct Config {
    pub bind_addr: String,
    pub database_url: String,
    /// CORS で許可するオリジン（例: https://fudeya-bunzo.com）
    pub allowed_origins: Vec<String>,
    /// Turnstile のトークンを発行してよいホスト名（allowed_origins から作る）
    pub allowed_hostnames: Vec<String>,
    pub turnstile_secret: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_user: String,
    pub smtp_pass: String,
    pub mail_from: String,
    pub mail_to: String,
}

fn required(key: &str) -> Result<String, String> {
    match env::var(key) {
        Ok(v) if !v.trim().is_empty() => Ok(v.trim().to_string()),
        _ => Err(format!("environment variable {key} is not set")),
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let allowed_origins: Vec<String> = required("ALLOWED_ORIGINS")?
            .split(',')
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let allowed_hostnames = allowed_origins
            .iter()
            .map(|o| o.trim_start_matches("https://").to_string())
            .collect();
        Ok(Self {
            bind_addr: env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into()),
            database_url: required("DATABASE_URL")?,
            allowed_origins,
            allowed_hostnames,
            turnstile_secret: required("TURNSTILE_SECRET")?,
            smtp_host: required("SMTP_HOST")?,
            smtp_port: env::var("SMTP_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(587),
            smtp_user: required("SMTP_USER")?,
            smtp_pass: required("SMTP_PASS")?,
            mail_from: required("MAIL_FROM")?,
            mail_to: required("MAIL_TO")?,
        })
    }
}
