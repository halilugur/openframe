use std::env;
use std::path::{Path, PathBuf};

/// Resolved locations of bundled binaries and resource directories.
#[derive(Debug, Clone, Default)]
pub struct BundledTools {
    pub resources_dir: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub headless_shell: Option<PathBuf>,
    pub styles_dir: Option<PathBuf>,
    pub recipes_dir: Option<PathBuf>,
    pub vendor_dir: Option<PathBuf>,
    pub tessdata_dir: Option<PathBuf>,
    pub sounds_dir: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
}

impl BundledTools {
    pub fn discover(resources_dir: Option<PathBuf>) -> Self {
        let mut out = Self {
            resources_dir: resources_dir.clone(),
            ..Default::default()
        };

        let exe_ext = if cfg!(windows) { ".exe" } else { "" };

        if let Some(res) = &resources_dir {
            let bin = res.join("bin");
            let ffmpeg_bin = bin.join(format!("ffmpeg{exe_ext}"));
            if ffmpeg_bin.is_file() {
                out.ffmpeg = Some(ffmpeg_bin);
            }
            let ffprobe_bin = bin.join(format!("ffprobe{exe_ext}"));
            if ffprobe_bin.is_file() {
                out.ffprobe = Some(ffprobe_bin);
            }
            let shell = bin
                .join("headless-shell")
                .join(format!("chrome-headless-shell{exe_ext}"));
            if shell.is_file() {
                out.headless_shell = Some(shell);
            }
            for (sub, slot) in [
                ("styles", &mut out.styles_dir),
                ("recipes", &mut out.recipes_dir),
                ("vendor", &mut out.vendor_dir),
                ("tessdata", &mut out.tessdata_dir),
                ("sounds", &mut out.sounds_dir),
                ("config", &mut out.config_dir),
            ] {
                let candidate = res.join(sub);
                if candidate.is_dir() {
                    *slot = Some(candidate);
                }
            }
        }

        // Environment variable overrides
        if let Ok(v) = env::var("OPENFRAME_FFMPEG")
            .or_else(|_| env::var("HYPERFRAMES_FFMPEG_PATH"))
        {
            let p = PathBuf::from(v);
            if p.is_file() {
                out.ffmpeg = Some(p);
            }
        }
        if let Ok(v) = env::var("HYPERFRAMES_FFPROBE_PATH") {
            let p = PathBuf::from(v);
            if p.is_file() {
                out.ffprobe = Some(p);
            }
        }
        if let Ok(v) = env::var("PRODUCER_HEADLESS_SHELL_PATH") {
            let p = PathBuf::from(v);
            if p.is_file() {
                out.headless_shell = Some(p);
            }
        }
        if let Ok(v) = env::var("OPENFRAME_STYLES_DIR") {
            let p = PathBuf::from(v);
            if p.is_dir() {
                out.styles_dir = Some(p);
            }
        }
        if let Ok(v) = env::var("OPENFRAME_RECIPES_DIR") {
            let p = PathBuf::from(v);
            if p.is_dir() {
                out.recipes_dir = Some(p);
            }
        }
        if let Ok(v) = env::var("OPENFRAME_VENDOR_DIR") {
            let p = PathBuf::from(v);
            if p.is_dir() {
                out.vendor_dir = Some(p);
            }
        }
        if let Ok(v) = env::var("OPENFRAME_TESSDATA_DIR") {
            let p = PathBuf::from(v);
            if p.is_dir() {
                out.tessdata_dir = Some(p);
            }
        }

        // Fallback to PATH for ffmpeg/ffprobe
        if out.ffmpeg.is_none() {
            out.ffmpeg = find_in_path(&format!("ffmpeg{exe_ext}"));
        }
        if out.ffprobe.is_none() {
            out.ffprobe = find_in_path(&format!("ffprobe{exe_ext}"));
        }

        out
    }

    pub fn ffmpeg_cmd(&self) -> PathBuf {
        self.ffmpeg
            .clone()
            .unwrap_or_else(|| PathBuf::from("ffmpeg"))
    }

    pub fn ffprobe_cmd(&self) -> PathBuf {
        self.ffprobe
            .clone()
            .unwrap_or_else(|| PathBuf::from("ffprobe"))
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Check common Homebrew location on Apple Silicon macOS
    let hb = Path::new("/opt/homebrew/bin").join(name);
    if hb.is_file() {
        return Some(hb);
    }
    None
}
