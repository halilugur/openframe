use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

use crate::scheme::{caption_file_allowed, caption_page_path, media_path_of, safe_join_under};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    Range { start: u64, end: u64 },
    Unsatisfiable,
}

/// Parses an HTTP `Range: bytes=...` header for a file of `size` bytes.
pub fn parse_byte_range(header: Option<&str>, size: u64) -> Option<ByteRange> {
    let raw = header?.trim();
    if raw.is_empty() {
        return None;
    }
    let spec = raw.strip_prefix("bytes=")?;
    if spec.contains(',') {
        // Multi-range not needed by HTML5 video players; treat as unsatisfiable or ignore
        return Some(ByteRange::Unsatisfiable);
    }
    if size == 0 {
        return Some(ByteRange::Unsatisfiable);
    }
    let (start_s, end_s) = spec.split_once('-')?;
    if start_s.is_empty() {
        // Suffix byte range: `-N`
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return Some(ByteRange::Unsatisfiable);
        }
        let start = size.saturating_sub(suffix);
        return Some(ByteRange::Range {
            start,
            end: size - 1,
        });
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= size {
        return Some(ByteRange::Unsatisfiable);
    }
    let end = if end_s.is_empty() {
        size - 1
    } else {
        let parsed_end: u64 = end_s.parse().ok()?;
        if parsed_end < start {
            return Some(ByteRange::Unsatisfiable);
        }
        parsed_end.min(size - 1)
    };
    Some(ByteRange::Range { start, end })
}

pub fn mime_type_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Tracks which filesystem roots and files the webview is permitted to stream via `openframe-app://app/media/`.
#[derive(Debug, Default, Clone)]
pub struct MediaAccess {
    inner: Arc<RwLock<MediaAccessInner>>,
}

#[derive(Debug, Default)]
struct MediaAccessInner {
    allowed_dirs: Vec<PathBuf>,
    allowed_files: HashSet<PathBuf>,
}

impl MediaAccess {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allow_dir(&self, dir: impl AsRef<Path>) {
        let p = fs::canonicalize(dir.as_ref()).unwrap_or_else(|_| dir.as_ref().to_path_buf());
        let mut guard = self.inner.write().unwrap();
        if !guard.allowed_dirs.contains(&p) {
            guard.allowed_dirs.push(p);
        }
    }

    pub fn allow_file(&self, file: impl AsRef<Path>) {
        let p = fs::canonicalize(file.as_ref()).unwrap_or_else(|_| file.as_ref().to_path_buf());
        let mut guard = self.inner.write().unwrap();
        guard.allowed_files.insert(p);
    }

    pub fn clear_files(&self) {
        let mut guard = self.inner.write().unwrap();
        guard.allowed_files.clear();
    }

    /// Checks whether `requested` canonicalizes to an explicitly allowed file or inside an allowed directory.
    pub fn is_allowed(&self, requested: &Path) -> Option<PathBuf> {
        let canonical = fs::canonicalize(requested).ok()?;
        if !canonical.is_file() {
            return None;
        }
        let guard = self.inner.read().unwrap();
        if guard.allowed_files.contains(&canonical) {
            return Some(canonical);
        }
        for dir in &guard.allowed_dirs {
            if canonical.starts_with(dir) {
                return Some(canonical);
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct ProtocolResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ProtocolResponse {
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: vec![
                ("Access-Control-Allow-Origin".into(), "*".into()),
                ("Cross-Origin-Resource-Policy".into(), "cross-origin".into()),
            ],
            body: Vec::new(),
        }
    }
}

/// Serves `openframe-app://app/media/<path>` with ETag (`304`), `Accept-Ranges: bytes`, and `206 Partial Content`.
pub fn handle_media_request(
    url: &str,
    method: &str,
    range_header: Option<&str>,
    if_none_match: Option<&str>,
    access: &MediaAccess,
) -> ProtocolResponse {
    if method != "GET" && method != "HEAD" {
        return ProtocolResponse::empty(405);
    }
    let Some(path_str) = media_path_of(url, cfg!(windows)) else {
        return ProtocolResponse::empty(404);
    };
    let Some(canonical) = access.is_allowed(Path::new(&path_str)) else {
        return ProtocolResponse::empty(404);
    };
    let Ok(meta) = fs::metadata(&canonical) else {
        return ProtocolResponse::empty(404);
    };
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let etag = format!("W/\"{size:x}-{mtime_ms:x}\"");
    let mime = mime_type_for_path(&canonical).to_string();

    let mut headers = vec![
        ("Content-Type".into(), mime),
        ("Accept-Ranges".into(), "bytes".into()),
        ("ETag".into(), etag.clone()),
        ("X-Content-Type-Options".into(), "nosniff".into()),
        ("Access-Control-Allow-Origin".into(), "*".into()),
        ("Cross-Origin-Resource-Policy".into(), "cross-origin".into()),
    ];

    if if_none_match.map(str::trim) == Some(etag.as_str()) {
        return ProtocolResponse {
            status: 304,
            headers,
            body: Vec::new(),
        };
    }

    let head_only = method == "HEAD";
    match parse_byte_range(range_header, size) {
        Some(ByteRange::Unsatisfiable) => {
            headers.push(("Content-Range".into(), format!("bytes */{size}")));
            ProtocolResponse {
                status: 416,
                headers,
                body: Vec::new(),
            }
        }
        Some(ByteRange::Range { start, end }) => {
            let len = (end - start + 1) as usize;
            headers.push(("Content-Length".into(), len.to_string()));
            headers.push(("Content-Range".into(), format!("bytes {start}-{end}/{size}")));
            let body = if head_only {
                Vec::new()
            } else {
                read_slice(&canonical, start, len).unwrap_or_default()
            };
            ProtocolResponse {
                status: 206,
                headers,
                body,
            }
        }
        None => {
            headers.push(("Content-Length".into(), size.to_string()));
            let body = if head_only || size == 0 {
                Vec::new()
            } else {
                fs::read(&canonical).unwrap_or_default()
            };
            ProtocolResponse {
                status: 200,
                headers,
                body,
            }
        }
    }
}

fn read_slice(path: &Path, start: u64, len: usize) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len];
    let mut read_total = 0;
    while read_total < len {
        let n = f.read(&mut buf[read_total..])?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);
    Ok(buf)
}

/// Serves static UI files from `renderer_dir` under `openframe-app://app/...`.
pub fn handle_app_asset_request(url_path: &str, renderer_dir: &Path) -> ProtocolResponse {
    let Some(target) = safe_join_under(renderer_dir, url_path) else {
        return ProtocolResponse::empty(404);
    };
    let Ok(canonical_root) = fs::canonicalize(renderer_dir) else {
        return ProtocolResponse::empty(404);
    };
    let Ok(canonical_file) = fs::canonicalize(&target) else {
        return ProtocolResponse::empty(404);
    };
    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return ProtocolResponse::empty(404);
    }
    let Ok(body) = fs::read(&canonical_file) else {
        return ProtocolResponse::empty(404);
    };
    let mime = mime_type_for_path(&canonical_file);
    ProtocolResponse {
        status: 200,
        headers: vec![
            ("Content-Type".into(), mime.into()),
            ("X-Content-Type-Options".into(), "nosniff".into()),
            ("Cache-Control".into(), "no-cache".into()),
            ("Access-Control-Allow-Origin".into(), "*".into()),
        ],
        body,
    }
}

/// Serves live caption sandbox pages (`openframe-cap://page/...` or `openframe-cap://live?...`).
pub fn handle_caption_request(raw_url: &str, app_data_dir: &Path) -> ProtocolResponse {
    if let Ok(u) = url::Url::parse(raw_url) {
        if u.host_str() == Some("live") {
            let mut text = String::from("Openframe Altyazı");
            let mut look = String::from("cinema");
            let mut accent = String::from("#e69156");
            for (k, v) in u.query_pairs() {
                match k.as_ref() {
                    "text" => text = v.into_owned(),
                    "look" => look = v.into_owned(),
                    "accent" => accent = v.into_owned(),
                    _ => {}
                }
            }
            let html = crate::hyperframes::render_caption_stage_html(&look, &text, &accent);
            return ProtocolResponse {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), "text/html; charset=utf-8".into()),
                    ("Access-Control-Allow-Origin".into(), "*".into()),
                ],
                body: html.into_bytes(),
            };
        }
    }
    let Some(file_str) = caption_page_path(raw_url, cfg!(windows)) else {
        return ProtocolResponse::empty(404);
    };
    let file = Path::new(&file_str);
    if !caption_file_allowed(file, app_data_dir) {
        return ProtocolResponse::empty(404);
    }
    let Ok(canonical_root) = fs::canonicalize(app_data_dir) else {
        return ProtocolResponse::empty(404);
    };
    let Ok(canonical_file) = fs::canonicalize(file) else {
        return ProtocolResponse::empty(404);
    };
    if !canonical_file.starts_with(&canonical_root) {
        return ProtocolResponse::empty(404);
    }
    let Ok(body) = fs::read(&canonical_file) else {
        return ProtocolResponse::empty(404);
    };
    ProtocolResponse {
        status: 200,
        headers: vec![
            ("Content-Type".into(), mime_type_for_path(&canonical_file).into()),
            ("Access-Control-Allow-Origin".into(), "*".into()),
        ],
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheme::media_url;

    #[test]
    fn byte_range_parsing_and_streaming() {
        let tmp = tempfile::tempdir().unwrap();
        let sample = tmp.path().join("clip.mp4");
        fs::write(&sample, b"0123456789abcdef").unwrap();

        let access = MediaAccess::new();
        access.allow_dir(tmp.path());

        let url = media_url(sample.to_str().unwrap());

        // Full 200
        let r200 = handle_media_request(&url, "GET", None, None, &access);
        assert_eq!(r200.status, 200);
        assert_eq!(r200.body, b"0123456789abcdef");

        // Partial 206
        let r206 = handle_media_request(&url, "GET", Some("bytes=2-5"), None, &access);
        assert_eq!(r206.status, 206);
        assert_eq!(r206.body, b"2345");

        // Unsatisfiable 416
        let r416 = handle_media_request(&url, "GET", Some("bytes=99-120"), None, &access);
        assert_eq!(r416.status, 416);

        // ETag 304
        let etag = r200
            .headers
            .iter()
            .find(|(k, _)| k == "ETag")
            .unwrap()
            .1
            .clone();
        let r304 = handle_media_request(&url, "GET", None, Some(&etag), &access);
        assert_eq!(r304.status, 304);
    }

    #[test]
    fn media_access_rejects_unlisted_and_symlink_escapes() {
        let tmp = tempfile::tempdir().unwrap();
        let allowed_dir = tmp.path().join("allowed");
        let secret_dir = tmp.path().join("secret");
        fs::create_dir_all(&allowed_dir).unwrap();
        fs::create_dir_all(&secret_dir).unwrap();
        let secret_file = secret_dir.join("key.txt");
        fs::write(&secret_file, b"top-secret").unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret_file, allowed_dir.join("link.txt")).unwrap();

        let access = MediaAccess::new();
        access.allow_dir(&allowed_dir);

        let url_secret = media_url(secret_file.to_str().unwrap());
        assert_eq!(
            handle_media_request(&url_secret, "GET", None, None, &access).status,
            404
        );

        #[cfg(unix)]
        {
            let url_link = media_url(allowed_dir.join("link.txt").to_str().unwrap());
            assert_eq!(
                handle_media_request(&url_link, "GET", None, None, &access).status,
                404
            );
        }
    }
}
