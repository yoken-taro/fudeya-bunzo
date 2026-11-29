-- お問い合わせフォームの受付内容
-- IPアドレスは保存しない（必要以上の個人情報を持たない）
CREATE TABLE contact_messages (
    id            BIGSERIAL   PRIMARY KEY,
    receipt       TEXT        NOT NULL UNIQUE,
    kind          TEXT        NOT NULL CHECK (kind IN ('opinion', 'request', 'inquiry')),
    name          TEXT,
    email         TEXT,
    message       TEXT        NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    mail_status   TEXT        NOT NULL DEFAULT 'pending' CHECK (mail_status IN ('pending', 'sent', 'failed')),
    mail_attempts INTEGER     NOT NULL DEFAULT 0,
    mailed_at     TIMESTAMPTZ
);

CREATE INDEX contact_messages_retry_idx ON contact_messages (mail_status, created_at);
