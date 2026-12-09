//! Mora Vault: one private Garage S3 bucket + scoped access key per account.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::auth::Auth;
use crate::{ApiError, ApiResult, AppState, db};

const REGION: &str = "garage";

fn creds_json(
    endpoint_url: &str,
    bucket: &str,
    access_key_id: &str,
    secret_access_key: &str,
) -> Value {
    json!({
        "endpoint_url": endpoint_url,
        "region": REGION,
        "bucket": bucket,
        "access_key_id": access_key_id,
        "secret_access_key": secret_access_key,
    })
}

pub async fn provision(State(app): State<AppState>, who: Auth) -> ApiResult<Json<Value>> {
    // Serialise provisioning so two clicks never create two buckets.
    let _guard = app.vault_lock.lock().await;

    let existing: Option<(String, String, String, String)> = app
        .db
        .lock()
        .query_row(
            "SELECT endpoint_url, bucket, access_key_id, secret_access_key FROM vault_buckets WHERE account_id = ?1",
            [&who.account_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((endpoint, bucket, key_id, secret)) = existing {
        return Ok(Json(creds_json(&endpoint, &bucket, &key_id, &secret)));
    }

    let bucket = format!("mora-vault-{}", &who.account_id[..12]);
    let endpoint = app.cfg.garage_endpoint.trim_end_matches('/').to_string();
    let (key_id, secret) = if app.cfg.garage_bin.exists() {
        garage_provision(&app.cfg.garage_bin, &bucket)
            .await
            .map_err(|e| {
                tracing::error!(bucket, error = %e, "garage provisioning failed");
                ApiError::new(StatusCode::BAD_GATEWAY, "storage provisioning failed")
            })?
    } else if let (Some(id), Some(secret)) = (
        &app.cfg.vault_access_key_id,
        &app.cfg.vault_secret_access_key,
    ) {
        tracing::warn!(
            bucket,
            "garage CLI not found; handing out MORA_VAULT_* credentials"
        );
        (id.clone(), secret.clone())
    } else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mora Vault storage is not configured on this server",
        ));
    };

    app.db.lock().execute(
        "INSERT INTO vault_buckets (id, account_id, endpoint_url, region, bucket, access_key_id, secret_access_key, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![db::new_id(), who.account_id, endpoint, REGION, bucket, key_id, secret, db::now()],
    )?;
    Ok(Json(creds_json(&endpoint, &bucket, &key_id, &secret)))
}

async fn garage(bin: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(format!(
            "garage {}: {}{}",
            args.join(" "),
            stdout,
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Create the bucket and a key that can only touch that bucket.
async fn garage_provision(bin: &std::path::Path, bucket: &str) -> Result<(String, String), String> {
    if let Err(e) = garage(bin, &["bucket", "create", bucket]).await {
        // A previous attempt may have created the bucket before failing later on.
        if !e.to_ascii_lowercase().contains("already exists") {
            return Err(e);
        }
    }
    let out = garage(bin, &["key", "create", &format!("{bucket}-key")]).await?;
    let field = |label: &str| {
        out.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(label)
                .then(|| v.trim().to_string())
        })
    };
    let key_id = field("Key ID").ok_or("garage key create: no Key ID in output")?;
    let secret = field("Secret key").ok_or("garage key create: no Secret key in output")?;
    garage(
        bin,
        &[
            "bucket", "allow", "--read", "--write", "--owner", bucket, "--key", &key_id,
        ],
    )
    .await?;
    Ok((key_id, secret))
}
