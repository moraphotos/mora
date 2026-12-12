//! `mora token create --db` -> real `mora serve` -> `mora stats` / `mora api` round-trip.

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use mora_core::{MoraDb, VaultKind};
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_mora");

/// Isolated from the caller's env and `~/.config/mora`.
fn mora(cfg_home: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(BIN);
    for (k, _) in std::env::vars() {
        if k.starts_with("MORA_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("XDG_CONFIG_HOME", cfg_home)
        .env("RUST_LOG", "warn")
        .args(args)
        .output()
        .unwrap()
}

fn ok_json(out: Output) -> Value {
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("JSON stdout")
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn token_create_db_then_remote_stats_and_api() {
    let dir = std::env::temp_dir().join(format!("mora-cli-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("mora.db");
    let (album_id, asset_id) = {
        let db = MoraDb::open(&db_path).unwrap();
        let owner = db
            .create_user_with_role("owner@example.com", "Owner", "owner")
            .unwrap();
        let vault = db
            .create_vault(
                "Family Shared Archive",
                VaultKind::Shared,
                &owner.id,
                None,
                false,
            )
            .unwrap();
        let asset = db
            .insert_asset(
                &vault.id,
                &owner.id,
                "one.jpg",
                "image/jpeg",
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let album = db
            .create_album(
                "Trip",
                "",
                Some(vault.id),
                &owner.id,
                std::slice::from_ref(&asset.id),
            )
            .unwrap();
        (album.id, asset.id)
    };
    let db = db_path.to_str().unwrap();

    // 1. Local NAS-side issuance, no server and no password.
    let created = ok_json(mora(
        &dir,
        &["token", "create", "--db", db, "--name", "ci", "--json"],
    ));
    let token = created["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("mora_pat_"));
    assert_eq!(created["info"]["scopes"], serde_json::json!(["admin"]));

    // 2. Real server on a free port.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    let mut serve = Command::new(BIN);
    for (k, _) in std::env::vars() {
        if k.starts_with("MORA_") {
            serve.env_remove(k);
        }
    }
    let _server = Server(
        serve
            .args(["serve", "--bind", &format!("127.0.0.1:{port}"), "--db", db])
            .args(["--cache-dir", dir.join("cache").to_str().unwrap()])
            .env("RUST_LOG", "warn")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let t0 = Instant::now();
    while !mora(&dir, &["health", "--url", &url]).status.success() {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "server did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // 3. Authenticated remote commands.
    let run = |args: &[&str]| {
        let flags = ["--url", &url, "--token", &token, "--json"];
        ok_json(mora(&dir, &[args, &flags].concat()))
    };
    assert_eq!(run(&["places"]), serde_json::json!([]));
    assert_eq!(
        run(&["memories", "--date", "2025-01-01"])["date"],
        "2025-01-01"
    );
    assert_eq!(run(&["duplicates", "--mode", "exact"])["total_groups"], 0);
    assert_eq!(
        run(&["albums", "reorder", &album_id, &asset_id])["sort_order"],
        "custom"
    );
    let stats = ok_json(mora(
        &dir,
        &["stats", "--url", &url, "--token", &token, "--json"],
    ));
    assert!(stats["library"]["files"].is_i64());
    assert!(stats["pipelines"]["prewarm"]["thumbs"].is_object());
    let vaults = ok_json(mora(
        &dir,
        &[
            "api", "GET", "/vaults", "--url", &url, "--token", &token, "--json",
        ],
    ));
    assert_eq!(vaults[0]["name"], "Family Shared Archive");
    let caps = ok_json(mora(&dir, &["capabilities", "--url", &url, "--json"]));
    assert_eq!(caps["openapi_url"], "/api/v1/openapi.json");

    // MORA_URL / MORA_TOKEN env work like the flags; human output is a table.
    let out = Command::new(BIN)
        .env("XDG_CONFIG_HOME", &dir)
        .env("MORA_URL", &url)
        .env("MORA_TOKEN", &token)
        .args(["vault", "list"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.starts_with("ID") && text.contains("Family Shared Archive"),
        "{text}"
    );

    // 4. No token -> 401 with a login hint.
    let out = mora(&dir, &["vault", "list", "--url", &url]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("401") && err.contains("mora login"), "{err}");

    // 5. Remote issuance of a read-only token; it cannot write.
    let read = ok_json(mora(
        &dir,
        &[
            "token", "create", "--name", "viewer", "--scopes", "read", "--url", &url, "--token",
            &token, "--json",
        ],
    ));
    let read_tok = read["token"].as_str().unwrap();
    let out = mora(
        &dir,
        &[
            "api",
            "POST",
            "/albums",
            "--data",
            r#"{"title":"x"}"#,
            "--url",
            &url,
            "--token",
            read_tok,
        ],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("403"));
    let album = ok_json(mora(
        &dir,
        &[
            "album", "create", "Kyoto", "--url", &url, "--token", &token, "--json",
        ],
    ));
    assert_eq!(album["title"], "Kyoto");

    // 6. Revocation is immediate.
    let id = read["info"]["id"].as_str().unwrap();
    ok_json(mora(
        &dir,
        &[
            "token", "revoke", id, "--url", &url, "--token", &token, "--json",
        ],
    ));
    let out = mora(
        &dir,
        &["api", "GET", "/vaults", "--url", &url, "--token", read_tok],
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("401"));
    let list = ok_json(mora(
        &dir,
        &["token", "list", "--url", &url, "--token", &token, "--json"],
    ));
    assert_eq!(list.as_array().unwrap().len(), 2);

    // 7. Pipelines over the CLI.
    let ps = ok_json(mora(
        &dir,
        &[
            "prewarm", "status", "--url", &url, "--token", &token, "--json",
        ],
    ));
    assert!(ps["thumbs"]["concurrency"].is_u64());
    let vi = ok_json(mora(
        &dir,
        &[
            "vision",
            "index",
            "--concurrency",
            "4",
            "--url",
            &url,
            "--token",
            &token,
            "--json",
        ],
    ));
    assert_eq!(vi["concurrency"], 4);

    drop(_server);
    let _ = std::fs::remove_dir_all(&dir);
}
