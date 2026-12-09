//! HTTP client for a running Mora server: URL/token resolution, requests, output.

use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use reqwest::{Method, Response, header};
use serde_json::{Map, Value, json};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

pub const DEFAULT_URL: &str = "http://127.0.0.1:2288";

/// Flags shared by every remote command.
#[derive(Args, Clone, Debug, Default)]
pub struct GlobalArgs {
    /// Mora server URL [config: ~/.config/mora/config.toml; default: http://127.0.0.1:2288]
    #[arg(long, global = true, env = "MORA_URL")]
    pub url: Option<String>,
    /// Personal Access Token (`mora_pat_…`) [config: ~/.config/mora/config.toml]
    #[arg(long, global = true, env = "MORA_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// Print raw JSON instead of tables
    #[arg(long, global = true)]
    pub json: bool,
}

// ---------------------------------------------------------------------------
// ~/.config/mora/config.toml (flat `key = "value"` lines)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Config {
    pub url: Option<String>,
    pub token: Option<String>,
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("mora").join("config.toml")
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut c = Config::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v
                .trim()
                .trim_matches('"')
                .replace("\\\"", "\"")
                .replace("\\\\", "\\");
            match k.trim() {
                "url" => c.url = Some(v),
                "token" => c.token = Some(v),
                _ => {}
            }
        }
        c
    }

    pub fn load() -> Self {
        std::fs::read_to_string(config_path())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn render(&self) -> String {
        let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let mut out = String::from("# Mora CLI — written by `mora login`\n");
        if let Some(u) = &self.url {
            out += &format!("url = {}\n", q(u));
        }
        if let Some(t) = &self.token {
            out += &format!("token = {}\n", q(t));
        }
        out
    }

    /// Write with `0600` permissions (it holds a token).
    pub fn save(&self) -> Res<PathBuf> {
        let path = config_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        opts.open(&path)?.write_all(self.render().as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(path)
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

pub struct Client {
    pub base: String,
    token: Option<String>,
    cookie: Option<String>,
    http: reqwest::Client,
    pub json: bool,
}

impl Client {
    /// Flag > env > config file > default.
    pub fn new(g: &GlobalArgs) -> Res<Self> {
        let cfg = Config::load();
        let base = g
            .url
            .clone()
            .or(cfg.url)
            .unwrap_or_else(|| DEFAULT_URL.into());
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token: g
                .token
                .clone()
                .or(cfg.token)
                .filter(|t| !t.trim().is_empty()),
            cookie: None,
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(3600))
                .build()?,
            json: g.json,
        })
    }

    pub fn with_cookie(mut self, cookie: String) -> Self {
        self.cookie = Some(cookie);
        self
    }

    /// `/vaults` -> `{base}/api/v1/vaults`; `/api/…` paths are kept as-is.
    pub fn url(&self, path: &str) -> String {
        let path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        if path.starts_with("/api/") {
            format!("{}{path}", self.base)
        } else {
            format!("{}/api/v1{path}", self.base)
        }
    }

    fn builder(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut rb = self.http.request(method, self.url(path));
        if let Some(t) = &self.token {
            rb = rb.bearer_auth(t);
        }
        if let Some(c) = &self.cookie {
            rb = rb.header(header::COOKIE, c);
        }
        rb
    }

    async fn check(resp: Response) -> Res<Response> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
            .unwrap_or(text);
        let hint = if status.as_u16() == 401 {
            "\nhint: run `mora login`, or pass --token / MORA_TOKEN"
        } else {
            ""
        };
        Err(format!("HTTP {status}: {msg}{hint}").into())
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> Res<Response> {
        let mut rb = self.builder(method, path);
        if !query.is_empty() {
            rb = rb.query(query);
        }
        if let Some(b) = body {
            rb = rb.json(b);
        }
        let resp = rb
            .send()
            .await
            .map_err(|e| format!("cannot reach {}: {e}", self.base))?;
        Self::check(resp).await
    }

    pub async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Res<Value> {
        let resp = self.send(method, path, &[], body.as_ref()).await?;
        Ok(resp.json().await.unwrap_or(Value::Null))
    }

    pub async fn get(&self, path: &str) -> Res<Value> {
        self.call(Method::GET, path, None).await
    }

    pub async fn get_q(&self, path: &str, query: &[(String, String)]) -> Res<Value> {
        let resp = self.send(Method::GET, path, query, None).await?;
        Ok(resp.json().await?)
    }

    pub async fn post(&self, path: &str, body: Value) -> Res<Value> {
        self.call(Method::POST, path, Some(body)).await
    }

    pub async fn post_empty(&self, path: &str) -> Res<Value> {
        self.call(Method::POST, path, None).await
    }

    pub async fn delete(&self, path: &str) -> Res<Value> {
        self.call(Method::DELETE, path, None).await
    }

    /// Binary response -> `(bytes, content_type)`.
    pub async fn bytes(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<Value>,
    ) -> Res<(Vec<u8>, String)> {
        let resp = self.send(method, path, query, body.as_ref()).await?;
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((resp.bytes().await?.to_vec(), ct))
    }

    pub async fn multipart(&self, path: &str, form: reqwest::multipart::Form) -> Res<Value> {
        let resp = self
            .builder(Method::POST, path)
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("cannot reach {}: {e}", self.base))?;
        Ok(Self::check(resp).await?.json().await?)
    }

    // -----------------------------------------------------------------------
    // Output
    // -----------------------------------------------------------------------

    /// `--json`: pretty JSON. Otherwise a table (arrays) or `key: value` lines.
    pub fn print(&self, v: &Value, columns: &[&str]) {
        if self.json {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        } else {
            print!("{}", render_human(v, columns));
        }
    }
}

fn cell(v: &Value) -> String {
    let s = match v {
        Value::Null => "-".into(),
        Value::Array(a) if a.is_empty() => "-".into(),
        Value::String(s) => s.clone(),
        Value::Array(a) if a.iter().all(|x| !x.is_object() && !x.is_array()) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| x.to_string())
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Array(a) => format!("[{} items]", a.len()),
        Value::Object(o) => format!("{{{} keys}}", o.len()),
        other => other.to_string(),
    };
    let s = s.replace('\n', " ");
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(59).collect::<String>())
    } else {
        s
    }
}

fn table(rows: &[Value], columns: &[&str]) -> String {
    let cols: Vec<String> = if columns.is_empty() {
        rows.first()
            .and_then(|r| r.as_object())
            .map(|o| {
                o.iter()
                    .filter(|(_, v)| !v.is_object() && !v.is_array())
                    .take(6)
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        columns.iter().map(|c| c.to_string()).collect()
    };
    let grid: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            cols.iter()
                .map(|c| {
                    cell(
                        r.pointer(&format!("/{}", c.replace('.', "/")))
                            .unwrap_or(&Value::Null),
                    )
                })
                .collect()
        })
        .collect();
    let widths: Vec<usize> = cols
        .iter()
        .enumerate()
        .map(|(i, c)| {
            grid.iter()
                .map(|r| r[i].chars().count())
                .chain([c.len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: Vec<String>| {
        let mut s = cells
            .iter()
            .zip(&widths)
            .map(|(c, w)| format!("{c:<w$}"))
            .collect::<Vec<_>>()
            .join("  ");
        s.truncate(s.trim_end().len());
        s + "\n"
    };
    let mut out = line(cols.iter().map(|c| c.to_uppercase()).collect());
    for r in grid {
        out += &line(r);
    }
    out
}

fn object_lines(o: &Map<String, Value>, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    for (k, v) in o {
        match v {
            Value::Object(inner) if indent < 6 && !inner.is_empty() => {
                out.push_str(&format!("{pad}{k}:\n"));
                object_lines(inner, indent + 2, out);
            }
            Value::Array(a) if !a.is_empty() && a.iter().all(|x| x.is_object()) && indent == 0 => {
                out.push_str(&format!("{pad}{k}:\n"));
                for l in table(a, &[]).lines() {
                    out.push_str(&format!("  {l}\n"));
                }
            }
            _ => out.push_str(&format!("{pad}{k}: {}\n", cell(v))),
        }
    }
}

pub fn render_human(v: &Value, columns: &[&str]) -> String {
    match v {
        Value::Array(a) if a.is_empty() => "(none)\n".into(),
        Value::Array(a) if a.iter().all(|x| x.is_object()) => table(a, columns),
        Value::Array(a) => a.iter().map(|x| cell(x) + "\n").collect(),
        Value::Object(o) => {
            let mut out = String::new();
            object_lines(o, 0, &mut out);
            out
        }
        Value::Null => String::new(),
        other => format!("{}\n", cell(other)),
    }
}

/// `{"a": 1}` or `@file.json`.
pub fn json_arg(s: &str) -> Res<Value> {
    let text = match s.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?,
        None => s.to_string(),
    };
    Ok(serde_json::from_str(&text).map_err(|e| format!("invalid JSON: {e}"))?)
}

/// Drop `null` fields so server defaults apply.
pub fn compact(v: Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(o.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        other => other,
    }
}

pub fn progress_line(label: &str, s: &Value) -> String {
    let n = |k: &str| s[k].as_u64().unwrap_or(0);
    let eta = s["eta_secs"]
        .as_u64()
        .map(|e| format!(" · ETA {}m{:02}s", e / 60, e % 60))
        .unwrap_or_default();
    let skipped = if s.get("skipped").is_some() {
        format!(" · {} skipped", n("skipped"))
    } else {
        String::new()
    };
    format!(
        "{label}: {}/{} done{skipped} · {} failed · {:.1}/s · x{}{eta}{}",
        n("completed"),
        n("total"),
        n("failed"),
        s["rate_per_sec"].as_f64().unwrap_or(0.0),
        n("concurrency"),
        if s["paused"] == json!(true) {
            " · paused"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_url_join() {
        let c = Config {
            url: Some("http://nas:2288".into()),
            token: Some("mora_pat_abc".into()),
        };
        assert_eq!(Config::parse(&c.render()), c);
        let client = Client {
            base: "http://nas:2288".into(),
            token: None,
            cookie: None,
            http: reqwest::Client::new(),
            json: false,
        };
        assert_eq!(client.url("/vaults"), "http://nas:2288/api/v1/vaults");
        assert_eq!(client.url("vaults"), "http://nas:2288/api/v1/vaults");
        assert_eq!(
            client.url("/api/v1/health"),
            "http://nas:2288/api/v1/health"
        );
    }

    #[test]
    fn human_rendering() {
        let rows =
            json!([{ "id": "a", "name": "Kyoto", "n": 3 }, { "id": "bb", "name": null, "n": 10 }]);
        let t = render_human(&rows, &["id", "name"]);
        assert_eq!(t, "ID  NAME\na   Kyoto\nbb  -\n");
        let o = render_human(&json!({ "lib": { "files": 2 } }), &[]);
        assert_eq!(o, "lib:\n  files: 2\n");
    }
}
