use std::time::Duration;

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};

use crate::config::Config;

pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    to: Mailbox,
}

/// メールにするための1件分の内容
pub struct Inquiry {
    pub receipt: String,
    pub kind: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub message: String,
    /// "2026-11-29 12:34" (JST)
    pub received_at: String,
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "opinion" => "ご意見",
        "request" => "ご要望",
        _ => "お問い合わせ",
    }
}

impl Mailer {
    pub fn new(cfg: &Config) -> Result<Self, String> {
        // starttls_relay: STARTTLS が使えないサーバーには送らない（平文で認証情報を流さない）
        let transport = AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.smtp_host)
            .map_err(|e| format!("smtp config: {e}"))?
            .port(cfg.smtp_port)
            .credentials(Credentials::new(
                cfg.smtp_user.clone(),
                cfg.smtp_pass.clone(),
            ))
            .timeout(Some(Duration::from_secs(20)))
            .build();
        let from_addr = cfg.mail_from.parse().map_err(|_| "MAIL_FROM is invalid")?;
        let to_addr = cfg.mail_to.parse().map_err(|_| "MAIL_TO is invalid")?;
        Ok(Self {
            transport,
            from: Mailbox::new(Some("筆屋文蔵 お問い合わせフォーム".into()), from_addr),
            to: Mailbox::new(None, to_addr),
        })
    }

    pub async fn send(&self, q: &Inquiry) -> Result<(), String> {
        let label = kind_label(&q.kind);
        let mut builder = Message::builder()
            .from(self.from.clone())
            .to(self.to.clone())
            .subject(format!("[筆屋文蔵] {label}（受付番号 {}）", q.receipt))
            .header(ContentType::TEXT_PLAIN);

        // 問い合わせた人のアドレスは From ではなく Reply-To に入れる（なりすましにしない）
        if let Some(email) = &q.email
            && let Ok(addr) = email.parse()
        {
            builder = builder.reply_to(Mailbox::new(None, addr));
        }

        let reply_note = if q.email.is_some() {
            "このメールに返信すると、問い合わせた方へ届きます。"
        } else {
            "メールアドレスの入力がないため、返信はできません。"
        };
        let body = format!(
            "筆屋文蔵サイトのフォームから届きました。\n\n\
             受付番号: {}\n\
             受付日時: {}（日本時間）\n\
             種別: {label}\n\
             お名前: {}\n\
             メールアドレス: {}\n\n\
             ---------------- 本文 ----------------\n\
             {}\n\
             --------------------------------------\n\n\
             {reply_note}\n",
            q.receipt,
            q.received_at,
            q.name.as_deref().unwrap_or("（未入力）"),
            q.email.as_deref().unwrap_or("（未入力）"),
            q.message,
        );

        let msg = builder.body(body).map_err(|e| format!("build: {e}"))?;
        self.transport
            .send(msg)
            .await
            .map(|_| ())
            // SMTPのエラー文には宛先が含まれることがあるので、種類だけを返す
            .map_err(|e| {
                if e.is_permanent() {
                    "smtp permanent error".to_string()
                } else if e.is_transient() {
                    "smtp transient error".to_string()
                } else {
                    "smtp connection error".to_string()
                }
            })
    }
}
