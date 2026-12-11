use std::path::{Component, Path, PathBuf};

/// Extension of an Openframe project file.
pub const PROJECT_EXT: &str = ".opn";

/// Marker prefix for paths stored inside the app's per-project cache directory.
pub const CACHE_MARK: &str = "opn-cache:";

/// Returns true for UNC/network share paths (`\\server\share` or `//server/share`).
pub fn is_share_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2
        && (bytes[0] == b'\\' || bytes[0] == b'/')
        && (bytes[1] == b'\\' || bytes[1] == b'/')
}

/// Returns true if `path` looks like an absolute Windows path (drive letter or UNC).
pub fn foreign_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    let is_drive = b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/');
    is_drive || path.starts_with("\\\\")
}

/// Validates a relative path inside a project's cache (`/`-separated, no `.` / `..`, no `\`, `:`, or control chars).
pub fn inside_cache(rest: &str) -> Option<String> {
    if rest.is_empty()
        || rest
            .chars()
            .any(|c| c == '\\' || c == ':' || (c as u32) < 0x20)
    {
        return None;
    }
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.iter().all(|p| !p.is_empty() && *p != "." && *p != "..") {
        Some(rest.to_string())
    } else {
        None
    }
}

/// Extracts the normalized relative cache path from `opn-cache:<rest>`, `own_cache`, or a known
/// `<data>/projects/<uuid>/cache/<rest>` directory pattern.
pub fn cache_rest(path: &str, own_cache: Option<&Path>) -> Option<String> {
    if let Some(rest) = path.strip_prefix(CACHE_MARK) {
        return inside_cache(rest);
    }

    if let Some(own) = own_cache {
        let p = Path::new(path);
        if p.is_absolute() {
            if let Ok(rel) = p.strip_prefix(own) {
                let s = rel
                    .components()
                    .filter_map(|c| match c {
                        Component::Normal(os) => os.to_str(),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("/");
                if !s.is_empty() {
                    return inside_cache(&s);
                }
            }
        }
    }

    // Match .../Openframe/projects/<uuid>/cache/<rest>
    let normalized = path.replace('\\', "/");
    let markers = ["/Openframe/projects/"];
    for marker in markers {
        if let Some(idx) = normalized.to_ascii_lowercase().find(&marker.to_ascii_lowercase()) {
            let after_marker = &normalized[idx + marker.len()..];
            // Expect <uuid>/cache/<rest>
            if let Some((uuid_part, rest_after_uuid)) = after_marker.split_once('/') {
                if is_uuid_like(uuid_part) {
                    if let Some(rest) = rest_after_uuid.strip_prefix("cache/") {
                        return inside_cache(rest);
                    }
                }
            }
        }
    }

    None
}

fn is_uuid_like(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
}

pub fn is_cache_path(path: &str, own_cache: Option<&Path>) -> bool {
    cache_rest(path, own_cache).is_some()
}

/// Converts an absolute path inside `base` into a forward-slash relative path for saving inside `.opn`.
pub fn relative_to(base: &Path, path: &str) -> String {
    let p = Path::new(path);
    if !p.is_absolute() {
        return path.to_string();
    }
    if let Ok(rel) = p.strip_prefix(base) {
        let joined = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => os.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if !joined.is_empty() {
            return joined;
        }
    }
    path.to_string()
}

/// Resolves a project-relative path under `base`; leaves absolute or foreign absolute paths unchanged.
pub fn absolute_under(base: &Path, path: &str) -> String {
    if path.is_empty() || Path::new(path).is_absolute() || foreign_absolute(path) {
        return path.to_string();
    }
    let mut out = PathBuf::from(base);
    for seg in path.split(['/', '\\']).filter(|s| !s.is_empty()) {
        out.push(seg);
    }
    out.to_string_lossy().into_owned()
}

/// Normalizes a path for saving in `.opn`: cache paths become `opn-cache:<rest>`, paths under `project_dir`
/// become relative, and others remain absolute.
pub fn pack_project_path(path: &str, project_dir: &Path, own_cache: Option<&Path>) -> String {
    if path.is_empty() {
        return String::new();
    }
    if let Some(rest) = cache_rest(path, own_cache) {
        return format!("{CACHE_MARK}{rest}");
    }
    relative_to(project_dir, path)
}

/// Restores a path when loading `.opn`: `opn-cache:<rest>` resolves under `own_cache` (if provided),
/// and relative paths resolve under `project_dir`.
pub fn unpack_project_path(path: &str, project_dir: &Path, own_cache: Option<&Path>) -> String {
    if path.is_empty() {
        return String::new();
    }
    if let Some(rest) = cache_rest(path, own_cache) {
        if let Some(cache) = own_cache {
            let mut out = PathBuf::from(cache);
            for seg in rest.split('/') {
                out.push(seg);
            }
            return out.to_string_lossy().into_owned();
        }
        return format!("{CACHE_MARK}{rest}");
    }
    absolute_under(project_dir, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_share_paths() {
        assert!(is_share_path(r"\\nas\media\clip.mp4"));
        assert!(is_share_path("//nas/media/clip.mp4"));
        assert!(!is_share_path("/Users/test/clip.mp4"));
    }

    #[test]
    fn roundtrips_cache_paths() {
        let cache = Path::new("/Users/test/Library/Application Support/Openframe/projects/abc/cache");
        let proj_dir = Path::new("/Users/test/Movies/Demo");
        let original = "/Users/test/Library/Application Support/Openframe/projects/abc/cache/proxies/a.mp4";
        let packed = pack_project_path(original, proj_dir, Some(cache));
        assert_eq!(packed, "opn-cache:proxies/a.mp4");
        let unpacked = unpack_project_path(&packed, proj_dir, Some(cache));
        assert_eq!(unpacked, original);
    }

    #[test]
    fn roundtrips_relative_paths() {
        let proj_dir = Path::new("/Users/test/Movies/Demo");
        let packed = pack_project_path("/Users/test/Movies/Demo/footage/intro.mp4", proj_dir, None);
        assert_eq!(packed, "footage/intro.mp4");
        let unpacked = unpack_project_path(&packed, proj_dir, None);
        assert_eq!(unpacked, "/Users/test/Movies/Demo/footage/intro.mp4");
    }

    #[test]
    fn rejects_traversal_in_cache_mark() {
        assert_eq!(cache_rest("opn-cache:../secret", None), None);
        assert_eq!(cache_rest("opn-cache:a\\b", None), None);
        assert_eq!(cache_rest("opn-cache:C:foo", None), None);
    }
}
