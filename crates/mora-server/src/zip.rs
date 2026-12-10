//! Streaming ZIP writer, method 0 ("store"): photos and videos are already compressed,
//! so each file is copied from disk in 256 KiB chunks through a small channel and the
//! archive never sits in memory. Sizes and CRC-32 follow each entry in a data
//! descriptor; ZIP64 records are added only when an entry or offset passes 4 GiB.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::time::SystemTime;

use axum::body::{Body, Bytes};
use chrono::{Datelike, Local, Timelike};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

pub struct ZipEntry {
    /// File name inside the archive; collisions become `name (2).ext`.
    pub name: String,
    pub path: PathBuf,
}

const CHUNK: usize = 256 * 1024;
const MAX32: u64 = 0xFFFF_FFFF;
/// General purpose flags: sizes in a data descriptor (bit 3) + UTF-8 names (bit 11).
const FLAGS: u16 = 0x0008 | 0x0800;

/// `IMG_1.JPG` -> `IMG_1 (n).JPG` (`n == 1` keeps the name).
pub fn numbered_name(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{name} ({n})"),
    }
}

/// First free numbered variant of `name`, compared case-insensitively.
pub fn unique_name(name: &str, taken: &mut HashSet<String>) -> String {
    (1..)
        .map(|n| numbered_name(name, n))
        .find(|c| taken.insert(c.to_lowercase()))
        .expect("unbounded")
}

/// `Content-Disposition` for a download named `name` (`.zip` appended), with an
/// ASCII fallback and the exact UTF-8 name (RFC 6266 / 5987).
pub fn content_disposition(name: &str) -> String {
    let base = name.trim().trim_end_matches(".zip").trim();
    let file = format!("{}.zip", if base.is_empty() { "Mora photos" } else { base });
    let ascii: String = file
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' && c != '/' => c,
            _ => '_',
        })
        .collect();
    let encoded: String = file
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

/// Stream `entries` as a ZIP body. Files that cannot be opened are skipped.
pub fn stream(entries: Vec<ZipEntry>) -> Body {
    let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(4);
    tokio::spawn(async move {
        if let Err(e) = write_archive(entries, &tx).await {
            let _ = tx.send(Err(e)).await;
        }
    });
    Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

struct Record {
    name: Vec<u8>,
    dos: (u16, u16),
    crc: u32,
    size: u64,
    offset: u64,
}

struct Out<'a> {
    tx: &'a mpsc::Sender<io::Result<Bytes>>,
    offset: u64,
}

impl Out<'_> {
    async fn send(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        self.offset += bytes.len() as u64;
        self.tx
            .send(Ok(Bytes::from(bytes)))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "client went away"))
    }
}

async fn write_archive(
    entries: Vec<ZipEntry>,
    tx: &mpsc::Sender<io::Result<Bytes>>,
) -> io::Result<()> {
    let mut out = Out { tx, offset: 0 };
    let mut taken = HashSet::new();
    let mut records = Vec::new();
    for entry in entries {
        let Ok(mut file) = tokio::fs::File::open(&entry.path).await else {
            continue;
        };
        let meta = file.metadata().await?;
        let zip64 = meta.len() >= MAX32;
        let name = unique_name(&entry.name, &mut taken).into_bytes();
        let dos = dos_time(meta.modified().unwrap_or_else(|_| SystemTime::now()));
        let offset = out.offset;
        out.send(local_header(&name, dos, zip64)).await?;

        let mut crc = crc32fast::Hasher::new();
        let mut size = 0u64;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            crc.update(&buf[..n]);
            size += n as u64;
            out.send(buf[..n].to_vec()).await?;
        }
        let crc = crc.finalize();
        out.send(data_descriptor(crc, size, zip64)).await?;
        records.push(Record {
            name,
            dos,
            crc,
            size,
            offset,
        });
    }

    let cd_offset = out.offset;
    let mut cd = Vec::new();
    for r in &records {
        cd.extend(central_header(r));
    }
    let cd_size = cd.len() as u64;
    out.send(cd).await?;
    let end = end_of_central_directory(records.len() as u64, cd_size, cd_offset, out.offset);
    out.send(end).await
}

fn dos_time(t: SystemTime) -> (u16, u16) {
    let t = chrono::DateTime::<Local>::from(t);
    if t.year() < 1980 {
        return (0, (1 << 5) | 1);
    }
    let time = ((t.hour() << 11) | (t.minute() << 5) | (t.second() / 2)) as u16;
    let date = ((((t.year() - 1980) as u32) << 9) | (t.month() << 5) | t.day()) as u16;
    (time, date)
}

fn le16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn le32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn le64(b: &mut Vec<u8>, v: u64) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn clamp32(v: u64) -> u32 {
    v.min(MAX32) as u32
}

fn local_header(name: &[u8], (time, date): (u16, u16), zip64: bool) -> Vec<u8> {
    let mut b = Vec::with_capacity(30 + name.len() + 20);
    le32(&mut b, 0x0403_4b50);
    le16(&mut b, if zip64 { 45 } else { 20 });
    le16(&mut b, FLAGS);
    le16(&mut b, 0); // stored
    le16(&mut b, time);
    le16(&mut b, date);
    le32(&mut b, 0); // crc + sizes follow in the data descriptor
    let unknown = if zip64 { u32::MAX } else { 0 };
    le32(&mut b, unknown);
    le32(&mut b, unknown);
    le16(&mut b, name.len() as u16);
    le16(&mut b, if zip64 { 20 } else { 0 });
    b.extend_from_slice(name);
    if zip64 {
        le16(&mut b, 0x0001);
        le16(&mut b, 16);
        le64(&mut b, 0);
        le64(&mut b, 0);
    }
    b
}

fn data_descriptor(crc: u32, size: u64, zip64: bool) -> Vec<u8> {
    let mut b = Vec::with_capacity(24);
    le32(&mut b, 0x0807_4b50);
    le32(&mut b, crc);
    if zip64 {
        le64(&mut b, size);
        le64(&mut b, size);
    } else {
        le32(&mut b, size as u32);
        le32(&mut b, size as u32);
    }
    b
}

fn central_header(r: &Record) -> Vec<u8> {
    let mut extra = Vec::new();
    if r.size >= MAX32 {
        le64(&mut extra, r.size);
        le64(&mut extra, r.size);
    }
    if r.offset >= MAX32 {
        le64(&mut extra, r.offset);
    }
    let zip64 = !extra.is_empty();
    let mut b = Vec::with_capacity(46 + r.name.len() + 4 + extra.len());
    le32(&mut b, 0x0201_4b50);
    le16(&mut b, 45); // made by: MS-DOS, spec 4.5
    le16(&mut b, if zip64 { 45 } else { 20 });
    le16(&mut b, FLAGS);
    le16(&mut b, 0);
    le16(&mut b, r.dos.0);
    le16(&mut b, r.dos.1);
    le32(&mut b, r.crc);
    le32(&mut b, clamp32(r.size));
    le32(&mut b, clamp32(r.size));
    le16(&mut b, r.name.len() as u16);
    le16(&mut b, if zip64 { 4 + extra.len() as u16 } else { 0 });
    le16(&mut b, 0); // comment
    le16(&mut b, 0); // disk
    le16(&mut b, 0); // internal attrs
    le32(&mut b, 0); // external attrs
    le32(&mut b, clamp32(r.offset));
    b.extend_from_slice(&r.name);
    if zip64 {
        le16(&mut b, 0x0001);
        le16(&mut b, extra.len() as u16);
        b.extend(extra);
    }
    b
}

fn end_of_central_directory(count: u64, cd_size: u64, cd_offset: u64, here: u64) -> Vec<u8> {
    let mut b = Vec::new();
    if count >= 0xFFFF || cd_size >= MAX32 || cd_offset >= MAX32 {
        le32(&mut b, 0x0606_4b50);
        le64(&mut b, 44);
        le16(&mut b, 45);
        le16(&mut b, 45);
        le32(&mut b, 0);
        le32(&mut b, 0);
        le64(&mut b, count);
        le64(&mut b, count);
        le64(&mut b, cd_size);
        le64(&mut b, cd_offset);
        le32(&mut b, 0x0706_4b50);
        le32(&mut b, 0);
        le64(&mut b, here);
        le32(&mut b, 1);
    }
    le32(&mut b, 0x0605_4b50);
    le16(&mut b, 0);
    le16(&mut b, 0);
    le16(&mut b, count.min(0xFFFF) as u16);
    le16(&mut b, count.min(0xFFFF) as u16);
    le32(&mut b, clamp32(cd_size));
    le32(&mut b, clamp32(cd_offset));
    le16(&mut b, 0);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colliding_names_are_numbered_case_insensitively() {
        let mut taken = HashSet::new();
        let names: Vec<String> = ["IMG_001.JPG", "img_001.jpg", "IMG_001.JPG", "README"]
            .iter()
            .map(|n| unique_name(n, &mut taken))
            .collect();
        assert_eq!(
            names,
            [
                "IMG_001.JPG",
                "img_001 (2).jpg",
                "IMG_001 (3).JPG",
                "README"
            ]
        );
        assert_eq!(numbered_name("README", 2), "README (2)");
    }

    #[test]
    fn content_disposition_keeps_utf8_and_has_ascii_fallback() {
        assert_eq!(
            content_disposition("Kyoto 京都"),
            "attachment; filename=\"Kyoto __.zip\"; filename*=UTF-8''Kyoto%20%E4%BA%AC%E9%83%BD.zip"
        );
    }
}
