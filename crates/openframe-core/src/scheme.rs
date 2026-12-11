use std::path::{Component, Path, PathBuf};

use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use url::Url;

pub const APP_SCHEME: &str = "openframe-app";
pub const APP_HOST: &str = "app";
pub const APP_ORIGIN: &str = "openframe-app://app";
pub const APP_PAGE: &str = "openframe-app://app/index.html";
pub const MEDIA_PATH: &str = "/media/";
pub const CAPTION_SCHEME: &str = "openframe-cap";
pub const CAPTION_HOST: &str = "page";

fn encode_segment(seg: &str) -> String {
    // Match JS encodeURIComponent behavior closely: keep A-Za-z0-9-_.!~*'()
    const CUSTOM: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    utf8_percent_encode(seg, CUSTOM).to_string()
}

/// Converts a local filesystem path into an `openframe-app://app/media/...` URL.
pub fn media_url(path: &str) -> String {
    let b = path.as_bytes();
    // Network share (`//...` or `\\...`)
    if b.len() >= 2 && (b[0] == b'/' || b[0] == b'\\') && (b[1] == b'/' || b[1] == b'\\') {
        return "about:blank".to_string();
    }
    // Windows drive path e.g. `C:\...` or `C:/...`
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        let drive = &path[..2];
        let rest: Vec<String> = path[3..]
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .map(encode_segment)
            .collect();
        return format!("{APP_ORIGIN}{MEDIA_PATH}{drive}/{}", rest.join("/"));
    }
    if !path.starts_with('/') {
        return "about:blank".to_string();
    }
    let rest: Vec<String> = path[1..]
        .split('/')
        .filter(|s| !s.is_empty())
        .map(encode_segment)
        .collect();
    format!("{APP_ORIGIN}{MEDIA_PATH}{}", rest.join("/"))
}

/// Extracts and validates the filesystem path from an `openframe-app://app/media/...` URL.
pub fn media_path_of(raw_url: &str, windows: bool) -> Option<String> {
    let u = Url::parse(raw_url).ok()?;
    if u.scheme() != APP_SCHEME || u.host_str() != Some(APP_HOST) || !u.path().starts_with(MEDIA_PATH) {
        return None;
    }
    // Extract raw pre-normalization path after `openframe-app://app/media/` so `%2e%2e` cannot collapse via WHATWG URL resolution.
    let prefix = format!("{APP_ORIGIN}{MEDIA_PATH}");
    let raw_after = raw_url.strip_prefix(&prefix)?;
    let raw_path_only = raw_after.split(['?', '#']).next().unwrap_or("");
    if raw_path_only.is_empty() {
        return None;
    }
    let raw_parts: Vec<&str> = raw_path_only.split('/').collect();
    if raw_parts.is_empty() || raw_parts.iter().any(|p| p.is_empty()) {
        return None;
    }

    let mut parts = Vec::with_capacity(raw_parts.len());
    for p in raw_parts {
        let decoded = percent_decode_str(p).decode_utf8().ok()?.into_owned();
        parts.push(decoded);
    }

    let is_drive = |s: &str| {
        let b = s.as_bytes();
        b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };

    for (i, p) in parts.iter().enumerate() {
        if p == "." || p == ".." || p.contains('\0') {
            return None;
        }
        if windows {
            if p.contains('\\') || p.contains('/') {
                return None;
            }
            if p.contains(':') && !(i == 0 && is_drive(p)) {
                return None;
            }
            if i > 0 && (p.ends_with('.') || p.ends_with(' ')) {
                return None;
            }
        } else if p.contains('/') {
            return None;
        }
    }

    if windows {
        if parts.len() < 2 || !is_drive(&parts[0]) {
            return None;
        }
        Some(format!("{}\\{}", parts[0], parts[1..].join("\\")))
    } else {
        Some(format!("/{}", parts.join("/")))
    }
}

/// Extracts the filesystem path from `openframe-cap://page/...`.
pub fn caption_page_path(raw_url: &str, windows: bool) -> Option<String> {
    let u = Url::parse(raw_url).ok()?;
    if u.scheme() != CAPTION_SCHEME || u.host_str() != Some(CAPTION_HOST) {
        return None;
    }
    let trimmed = u.path().trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return None;
        }
        let decoded = percent_decode_str(seg).decode_utf8().ok()?.into_owned();
        if decoded == "." || decoded == ".." || decoded.contains('\0') || decoded.contains('/') {
            return None;
        }
        parts.push(decoded);
    }
    if windows {
        if parts.len() < 2 {
            return None;
        }
        Some(format!("{}\\{}", parts[0], parts[1..].join("\\")))
    } else {
        Some(format!("/{}", parts.join("/")))
    }
}

/// Validates allowed live caption asset files:
/// `<root>/.../cache/captions/live/<key>/<file>` with allowed extensions.
pub fn caption_file_allowed(file: &Path, root: &Path) -> bool {
    let Ok(rel) = file.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str().map(str::to_string),
            _ => None,
        })
        .collect();
    if parts.len() < 4 {
        return false;
    }
    let live_idx = parts
        .iter()
        .enumerate()
        .position(|(i, p)| p == "live" && i >= 2 && parts[i - 1] == "captions" && parts[i - 2] == "cache");
    let Some(live) = live_idx else {
        return false;
    };
    if parts.len() != live + 3 {
        return false;
    }
    let ext = file
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s.to_ascii_lowercase()))
        .unwrap_or_default();
    matches!(ext.as_str(), ".html" | ".js" | ".ttf" | ".otf" | ".woff" | ".woff2")
}

/// Checks that `candidate` resolves inside `root` without leaving it via `..`.
pub fn safe_join_under(root: &Path, rel_url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode_str(rel_url_path).decode_utf8().ok()?;
    let rel = decoded.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') || part.contains('\0') {
            return None;
        }
        out.push(part);
    }
    if out == root {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_url_and_path_roundtrip_with_unicode() {
        let p = "/Users/halil/Videolar/çekim #1%.mp4";
        let u = media_url(p);
        assert!(u.starts_with("openframe-app://app/media/Users/halil/Videolar/"));
        let back = media_path_of(&u, false).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn rejects_traversal_and_unc() {
        assert_eq!(media_url("//server/share/a.mp4"), "about:blank");
        assert_eq!(media_url(r"\\server\share\a.mp4"), "about:blank");
        assert_eq!(
            media_path_of("openframe-app://app/media/Users/%2e%2e/etc/passwd", false),
            None
        );
        assert_eq!(
            media_path_of("openframe-app://app/media/Users/a%00b/x.mp4", false),
            None
        );
    }
}
