//! SQLite (WAL) store. One connection behind a mutex: every query is short and
//! the binary serves a single VPS, so there is no pool to tune.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, Transaction, params};

pub struct Db(Mutex<Connection>);

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS accounts (
    id                 TEXT PRIMARY KEY,
    email              TEXT NOT NULL UNIQUE,
    password_hash      TEXT NOT NULL,
    display_name       TEXT NOT NULL DEFAULT '',
    plan               TEXT NOT NULL DEFAULT 'free' CHECK (plan IN ('free', 'pro')),
    balance_cents      INTEGER NOT NULL DEFAULT 0,
    stripe_customer_id TEXT,
    created_at         TEXT NOT NULL
);

-- `token` holds the SHA-256 of the cookie value, never the cookie itself.
CREATE TABLE IF NOT EXISTS sessions (
    token      TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS api_keys (
    id           TEXT PRIMARY KEY,
    account_id   TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    key_hash     TEXT NOT NULL UNIQUE,
    key_prefix   TEXT NOT NULL,
    label        TEXT NOT NULL DEFAULT '',
    created_at   TEXT NOT NULL,
    last_used_at TEXT,
    revoked_at   TEXT
);
CREATE INDEX IF NOT EXISTS api_keys_account ON api_keys(account_id);

CREATE TABLE IF NOT EXISTS device_codes (
    device_code      TEXT PRIMARY KEY,
    user_code        TEXT NOT NULL UNIQUE,
    status           TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'consumed')),
    account_id       TEXT REFERENCES accounts(id) ON DELETE CASCADE,
    issued_key_plain TEXT,
    expires_at       TEXT NOT NULL,
    created_at       TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ledger_entries (
    id           TEXT PRIMARY KEY,
    account_id   TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    event_id     TEXT NOT NULL UNIQUE,
    mode         TEXT NOT NULL CHECK (mode IN ('sandbox', 'live')),
    kind         TEXT NOT NULL CHECK (kind IN ('topup', 'subscription', 'compute_reserve',
                                               'compute_settle', 'compute_release', 'storage')),
    amount_cents INTEGER NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    created_at   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ledger_account ON ledger_entries(account_id);

CREATE TABLE IF NOT EXISTS relay_slugs (
    slug              TEXT PRIMARY KEY,
    account_id        TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at        TEXT NOT NULL,
    last_connected_at TEXT,
    bytes_proxied     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS vault_buckets (
    id                TEXT PRIMARY KEY,
    account_id        TEXT NOT NULL UNIQUE REFERENCES accounts(id) ON DELETE CASCADE,
    endpoint_url      TEXT NOT NULL,
    region            TEXT NOT NULL,
    bucket            TEXT NOT NULL,
    access_key_id     TEXT NOT NULL,
    secret_access_key TEXT NOT NULL,
    used_bytes        INTEGER NOT NULL DEFAULT 0,
    created_at        TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS compute_jobs (
    id          TEXT PRIMARY KEY,
    account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    status      TEXT NOT NULL CHECK (status IN ('queued', 'running', 'done', 'failed')),
    cost_cents  INTEGER NOT NULL DEFAULT 0,
    worker_id   TEXT,
    created_at  TEXT NOT NULL,
    finished_at TEXT
);
"#;

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self(Mutex::new(conn)))
    }

    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// UTC timestamp in a fixed RFC 3339 form, so string comparison orders correctly.
pub fn now() -> String {
    ts(chrono::Utc::now())
}

pub fn ts(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn in_secs(secs: i64) -> String {
    ts(chrono::Utc::now() + chrono::Duration::seconds(secs))
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// One ledger movement. `amount_cents` is positive for credits and negative for debits.
pub struct Entry<'a> {
    pub account_id: &'a str,
    pub event_id: &'a str,
    pub mode: &'a str,
    pub kind: &'a str,
    pub amount_cents: i64,
    pub description: &'a str,
}

/// Insert a ledger entry and move the account balance by the same amount, inside
/// the caller's transaction. Returns `false` (and changes nothing) when the
/// `event_id` was already recorded, which makes Stripe retries and job replays
/// idempotent.
pub fn apply(tx: &Transaction<'_>, e: &Entry<'_>) -> rusqlite::Result<bool> {
    let inserted = tx.execute(
        "INSERT INTO ledger_entries (id, account_id, event_id, mode, kind, amount_cents, description, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(event_id) DO NOTHING",
        params![new_id(), e.account_id, e.event_id, e.mode, e.kind, e.amount_cents, e.description, now()],
    )?;
    if inserted == 0 {
        return Ok(false);
    }
    tx.execute(
        "UPDATE accounts SET balance_cents = balance_cents + ?1 WHERE id = ?2",
        params![e.amount_cents, e.account_id],
    )?;
    Ok(true)
}
