//! Minimal path-style S3 client with AWS SigV4 (AWS S3 incl. China regions,
//! Cloudflare R2, Garage, MinIO, Mora Cloud).

use hmac::{Hmac, Mac};
use mora_core::{MoraError, Result};
use reqwest::{Method, Url};
use sha2::{Digest, Sha256};

use crate::crypto::hex;

#[derive(Clone)]
pub struct S3 {
    endpoint: Url,
    pub region: String,
    pub bucket: String,
    access_key_id: String,
    secret_access_key: String,
    http: reqwest::Client,
}

fn hmac(key: &[u8], msg: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(msg.as_bytes());
    m.finalize().into_bytes().to_vec()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// RFC 3986 encoding as SigV4 wants it (`/` kept only in paths).
fn uri_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn s3_err(method: &Method, key: &str, e: impl std::fmt::Display) -> MoraError {
    MoraError::BadRequest(format!("S3 {method} {key}: {e}"))
}

impl S3 {
    pub fn new(
        endpoint_url: &str,
        region: &str,
        bucket: &str,
        access_key_id: &str,
        secret_access_key: &str,
        http: reqwest::Client,
    ) -> Result<Self> {
        let endpoint = Url::parse(endpoint_url.trim_end_matches('/'))
            .map_err(|e| MoraError::BadRequest(format!("invalid endpoint_url: {e}")))?;
        if endpoint.host_str().is_none() {
            return Err(MoraError::BadRequest("endpoint_url has no host".into()));
        }
        Ok(Self {
            endpoint,
            region: if region.trim().is_empty() {
                "us-east-1".into()
            } else {
                region.trim().into()
            },
            bucket: bucket.trim().into(),
            access_key_id: access_key_id.trim().into(),
            secret_access_key: secret_access_key.trim().into(),
            http,
        })
    }

    /// Sign and send. `query` must already be sorted by key.
    async fn send(
        &self,
        method: Method,
        key: &str,
        query: &[(&str, String)],
        body: Vec<u8>,
        signed_extra: &[(&str, String)],
        range: Option<String>,
    ) -> Result<reqwest::Response> {
        let now = chrono::Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date = now.format("%Y%m%d").to_string();
        let host = match self.endpoint.port() {
            Some(p) => format!("{}:{p}", self.endpoint.host_str().unwrap_or("")),
            None => self.endpoint.host_str().unwrap_or("").to_string(),
        };
        let path = format!(
            "{}/{}/{}",
            self.endpoint.path().trim_end_matches('/'),
            uri_encode(&self.bucket, false),
            uri_encode(key, true)
        );
        let path = if key.is_empty() {
            path.trim_end_matches('/').to_string()
        } else {
            path
        };
        let canonical_query = query
            .iter()
            .map(|(k, v)| format!("{}={}", uri_encode(k, false), uri_encode(v, false)))
            .collect::<Vec<_>>()
            .join("&");
        let payload_hash = sha256_hex(&body);

        let mut headers: Vec<(String, String)> = vec![
            ("host".into(), host),
            ("x-amz-content-sha256".into(), payload_hash.clone()),
            ("x-amz-date".into(), amz_date.clone()),
        ];
        for (k, v) in signed_extra {
            headers.push((k.to_ascii_lowercase(), v.trim().to_string()));
        }
        headers.sort();
        let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let signed_headers = headers
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>()
            .join(";");
        let canonical_request = format!(
            "{method}\n{path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let k_date = hmac(format!("AWS4{}", self.secret_access_key).as_bytes(), &date);
        let k_region = hmac(&k_date, &self.region);
        let k_service = hmac(&k_region, "s3");
        let k_signing = hmac(&k_service, "aws4_request");
        let signature = hex(&hmac(&k_signing, &string_to_sign));
        let auth = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.access_key_id
        );

        let mut url = self.endpoint.clone();
        url.set_path(&path);
        url.set_query((!canonical_query.is_empty()).then_some(canonical_query.as_str()));
        let mut req = self
            .http
            .request(method.clone(), url)
            .header("authorization", auth);
        for (k, v) in headers.iter().filter(|(k, _)| k != "host") {
            req = req.header(k, v);
        }
        if let Some(r) = range {
            req = req.header("range", r);
        }
        if !body.is_empty() {
            req = req.body(body);
        }
        let resp = req.send().await.map_err(|e| s3_err(&method, key, e))?;
        if resp.status().is_success() || resp.status().as_u16() == 404 {
            return Ok(resp);
        }
        let status = resp.status();
        let text: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(400)
            .collect();
        Err(s3_err(&method, key, format!("HTTP {status}: {text}")))
    }

    pub async fn put(&self, key: &str, body: Vec<u8>, storage_class: Option<&str>) -> Result<()> {
        let extra: Vec<(&str, String)> = storage_class
            .filter(|c| !c.is_empty() && *c != "STANDARD")
            .map(|c| vec![("x-amz-storage-class", c.to_string())])
            .unwrap_or_default();
        let resp = self.send(Method::PUT, key, &[], body, &extra, None).await?;
        if resp.status().as_u16() == 404 {
            return Err(s3_err(&Method::PUT, key, "bucket not found"));
        }
        Ok(())
    }

    /// `range` is inclusive `(first_byte, last_byte)`.
    pub async fn get(&self, key: &str, range: Option<(u64, u64)>) -> Result<Vec<u8>> {
        let resp = self
            .send(
                Method::GET,
                key,
                &[],
                vec![],
                &[],
                range.map(|(a, b)| format!("bytes={a}-{b}")),
            )
            .await?;
        if resp.status().as_u16() == 404 {
            return Err(MoraError::NotFound(format!("s3 object {key}")));
        }
        Ok(resp
            .bytes()
            .await
            .map_err(|e| s3_err(&Method::GET, key, e))?
            .to_vec())
    }

    /// Object size, or `None` when it does not exist.
    pub async fn head(&self, key: &str) -> Result<Option<u64>> {
        let resp = self.send(Method::HEAD, key, &[], vec![], &[], None).await?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        Ok(resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok()))
    }

    /// `(key, size)` of every object under `prefix` (ListObjectsV2, paginated).
    pub async fn list(&self, prefix: &str) -> Result<Vec<(String, u64)>> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut q: Vec<(&str, String)> = Vec::new();
            if let Some(t) = &token {
                q.push(("continuation-token", t.clone()));
            }
            q.push(("list-type", "2".into()));
            q.push(("prefix", prefix.into()));
            let resp = self.send(Method::GET, "", &q, vec![], &[], None).await?;
            let xml = resp
                .text()
                .await
                .map_err(|e| s3_err(&Method::GET, prefix, e))?;
            for item in xml.split("<Contents>").skip(1) {
                if let (Some(k), Some(s)) = (xml_tag(item, "Key"), xml_tag(item, "Size")) {
                    out.push((xml_unescape(k), s.parse().unwrap_or(0)));
                }
            }
            token = (xml_tag(&xml, "IsTruncated") == Some("true"))
                .then(|| xml_tag(&xml, "NextContinuationToken").map(xml_unescape))
                .flatten();
            if token.is_none() {
                return Ok(out);
            }
        }
    }
}

fn xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(&xml[start..end])
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigv4_matches_aws_reference_signing_key() {
        // AWS SigV4 docs example: secret, 20120215, us-east-1, iam.
        let k = hmac(b"AWS4wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "20120215");
        let k = hmac(&k, "us-east-1");
        let k = hmac(&k, "iam");
        let k = hmac(&k, "aws4_request");
        assert_eq!(
            hex(&k),
            "f4780e2d9f65fa895f9c67b32ce1baf0b0d8a43505a000a1a9e090d414db404d"
        );
        assert_eq!(uri_encode("a b/c+d", true), "a%20b/c%2Bd");
        assert_eq!(
            xml_tag("<a><Key>x&amp;y</Key></a>", "Key").map(xml_unescape),
            Some("x&y".into())
        );
    }
}
