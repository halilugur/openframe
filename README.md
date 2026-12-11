<h1 align="center"><img src="docs/logo.svg" alt="openframe" width="360"></h1>

<p align="center"><strong>Cut, grade, mix, and automate — natively.</strong></p>

<p align="center">
A native non-linear desktop video editor built in pure Rust and Tauri v2: an atomic
<code>.opn</code> project engine, multi-track NLE, 3D LUT color grading, audio DSP,
adaptive captions, AI/Vision pipelines, and a 76-tool MCP server — in
<strong>one macOS binary</strong>.
</p>

<p align="center">
<a href="https://www.rust-lang.org/">Rust</a> ·
<a href="https://v2.tauri.app/">Tauri v2</a> ·
macOS Apple Silicon ·
v0.1.1 ·
<a href="LICENSE">MIT License</a>
</p>

---

**openframe** is a programmable, hardware-accelerated non-linear video editor
for macOS. Every sequence, clip, transition, color grade, keyframe, caption, and
audio mix lives in a single `.opn` project document. Whether you edit interactively
in the multi-window desktop studio, drive the timeline from a Rust pipeline, or
direct a cut over MCP from an AI coding agent, every change flows through the same
timeline engine and undo stack before compiling down to smooth 60 fps MP4 via
Apple Silicon VideoToolbox.

![The Openframe desktop editor](docs/screenshots/editor.png)
*The desktop studio: media bin, multi-track timeline (`V1`–`V3` / `A1`–`A3`), live stage preview, and clip/color inspector.*

<p align="center">
  <img src="docs/screenshots/frame-01.png" width="24%" alt="Cinema opening title overlay">
  <img src="docs/screenshots/frame-02.png" width="24%" alt="Graded sequence with adaptive caption">
  <img src="docs/screenshots/frame-03.png" width="24%" alt="HyperFrames callout card at 60 fps">
  <img src="docs/screenshots/frame-04.png" width="24%" alt="Golden-hour LUT and title badge">
</p>
<p align="center"><em>Four rendered 60 fps frames — animated title overlays, adaptive-contrast captions, HyperFrames callouts, and 3D `.cube` LUT grading.</em></p>

---

## Why this exists

Desktop video editors rarely expose their real timeline, grading, and DSP engine to
automation without fragile scripting glue. **openframe** keeps both the native
Tauri desktop UI and a full 76-tool Model Context Protocol server wired directly
into the exact same in-memory `OpnFile` session and Rust edit operations:

- **Atomic `.opn` document model** — lossless JSON v1 schema with multi-sequence
  projects (`16:9` master, `9:16` Reels/Shorts, `1:1` square, nested compounds),
  portable relative & `opn-cache:` path normalization, atomic temp-file writes,
  and per-sequence labeled undo/redo history.
- **Non-linear cut engine** — razor split, trim, slip, speed/stretch, reverse,
  freeze-frame, ripple delete, open/close gaps, rolling edits, linked clips,
  adjustment layers, nested sequences (`nest://`), and multi-transition `xfade`
  crossfades.
- **Color grading & 3D LUTs** — lift/gamma/gain color wheels, exposure,
  contrast, saturation, temperature, vignette, FFmpeg frame histogram auto-grade,
  and 33×33×33 `.cube` 3D LUT generation and export.
- **Audio DSP, ducking & SFX** — per-track EQ, high-pass filters, noise gating,
  voice isolation, voice-triggered sidechain ducking (`sidechaincompress` with
  full-timeline padding), coarse-to-fine cross-correlation multicam mic sync,
  waveform peaks, procedural SFX synthesis, and **90** bundled `.opus` sound
  effects.
- **Captions, subtitles & HyperFrames** — word-timed captions rendered directly
  via `tiny-skia` and `ab_glyph` with adaptive luminance contrast pills, SRT/VTT
  import & export, live `openframe-cap://` sandbox previews, **137** curated
  visual styles, and **4** parametric HyperFrames animation recipes.
- **Apple Vision & AI workflows (BYOK)** — face detection, portrait person
  segmentation masks, screen-zoom motion detection, beat/filler/retake
  analysis, transcription, translation, TTS, and OS Keychain credential storage
  for 9 providers (`anthropic`, `openai`, `gemini`, `xai`, `minimax`, `zai`,
  `openrouter`, `lmstudio`, `ollama`).
- **Multi-window Tauri v2 studio** — synchronized main editor, welcome/start
  launcher (`#start`), external preview viewer (`#mirror`), floating AVFoundation
  recorder bar (`#recbar`), custom `openframe-app://` HTTP 206 byte-range media
  streaming, and smooth VideoToolbox (`h264_videotoolbox` / `hevc_videotoolbox`)
  60 fps CFR export.
- **76-tool MCP server + stdio bridge** — localhost Streamable HTTP/SSE server
  (`127.0.0.1:47361/mcp` with 64-char hex Bearer token and loopback Origin
  guards) plus `--mcp-stdio` JSON-RPC 2.0 mode.

---

## Quickstart

```bash
git clone https://github.com/halilugur/openframe.git
cd openframe

# Run all workspace unit + integration tests
cargo test --workspace

# Launch the native desktop editor (starts MCP on 127.0.0.1:47361 automatically)
cargo run -p openframe-app
```

To build a release macOS `.app` bundle and distributable disk image:

```bash
./scripts/package-dmg.sh
# → dist/Openframe-0.1.1-mac-arm64.dmg
```

Run end-to-end Rust showcase pipelines straight from the workspace examples
(renders synthetic/procedural 60 fps clips, orchestrates audio, builds `.opn`
projects, and exports mastered MP4s):

```bash
cargo run -p openframe-cut --example full_stack_showcase
cargo run -p openframe-cut --example directors_cut
cargo run -p openframe-cut --example short_film
```

---

## The project and its tools

```
             ┌───────────────┐   JSON-RPC / Streamable HTTP
   AI Agent ─┤ 127.0.0.1:47361├───────────┐
             │  (--mcp-stdio) │           ▼
             └───────────────┘     openframe-app (Tauri v2)
                                          │  shared AppState, History,
   Desktop UI ◄───── openframe_invoke ────┤  openframe-app:// HTTP 206,
   (assets/ui) ────►   & app events       │  openframe-cap://
                                          ▼
                                 project.opn ◄──► openframe-cut
                                          │         (NLE, LUTs, DSP, Captions)
                                          ▼
                             ffmpeg + VideoToolbox ──► 60 fps .mp4 / .gif
```

### MCP surface

When **openframe** launches, it binds a local MCP endpoint at
`http://127.0.0.1:47361/mcp` and stores a 64-character Bearer token in your
application data directory (`mcp.json`). One-click config snippets are built
into **Settings → MCP**, or register directly with Claude Code:

```bash
claude mcp add --transport http openframe http://127.0.0.1:47361/mcp \
  --header "Authorization: Bearer <YOUR_TOKEN>"
```

For headless JSON-RPC 2.0 stdio transport:

```json
{
  "mcpServers": {
    "openframe": {
      "command": "/Applications/Openframe.app/Contents/MacOS/openframe",
      "args": ["--mcp-stdio"]
    }
  }
}
```

Available **76 MCP tools**:

- **Inspection & State**: `get_project_info`, `list_clips`, `list_tracks`, `list_sequences`, `list_markers`, `list_media`, `list_jobs`, `find_missing_media`
- **Timeline & Editing**: `add_media`, `remove_media`, `add_marker`, `set_marker`, `clear_markers`, `razor`, `move_clip`, `trim_clip`, `remove_clip`, `ripple_delete`, `open_gap`, `close_all_gaps`, `roll_clip`, `slip_clip`, `stretch_clip`, `reverse_clips`, `freeze_frame`, `set_clip_speed`, `set_clip_gain`, `set_clips_muted`, `set_clip_transform`, `set_clip_fades`, `set_transition`, `crossfade`, `link_clips`, `unlink_clip`, `nest_sequence`, `make_compound`, `add_adjustment`, `new_sequence`, `open_sequence`, `undo`, `redo`
- **Grading, Vision & Graphics**: `put_title`, `set_clip_grade`, `ai_auto_grade`, `generate_lut`, `set_project_lut`, `set_clip_stabilize`, `detect_faces`, `add_blur`, `set_multicam`, `follow_speakers`, `set_camera_layout`, `set_screen_zoom`, `list_recipes`, `animate_hyperframe`
- **Audio & Captions**: `set_track_fx`, `set_ducking`, `estimate_audio_sync`, `search_sounds`, `place_sound`, `compose_captions`, `import_srt`, `export_srt`, `export_vtt`, `synthesize_voiceover`
- **AI Analysis & Export**: `transcribe_audio`, `detect_fillers`, `detect_retakes`, `detect_beats`, `translate_captions`, `find_shorts`, `suggest_broll`, `save_project`, `export_video`, `export_gif`, `export_cover`

---

## Architecture

| Crate / Folder | Path | Role |
| :--- | :--- | :--- |
| **`openframe-project`** | [`crates/openframe-project`](crates/openframe-project) | `.opn` v1 schema, atomic load/save, relative & `opn-cache:` path normalization, undo/redo history, settings, recent projects, user libraries |
| **`openframe-core`** | [`crates/openframe-core`](crates/openframe-core) | Binary discovery (`ffmpeg`/`ffprobe`), HTTP 206 byte-range `openframe-app://` & `openframe-cap://` protocols, probing, thumbnails, waveform peaks, proxies, scene detection, built-in SFX & style catalogs, incremental view diffing |
| **`openframe-cut`** | [`crates/openframe-cut`](crates/openframe-cut) | Non-linear cut ops, multicam/PiP, `.cube` 3D LUT & color grading, audio DSP/ducking/sync, adaptive caption rendering (`tiny-skia` + `ab_glyph`), SRT/VTT, full FFmpeg export compiler |
| **`openframe-ai`** | [`crates/openframe-ai`](crates/openframe-ai) | macOS Keychain secret storage (`keyring`), provider presets, beat detection, filler/retake/silence analysis, transcription, translation, TTS, visual clip indexing, highlight & B-roll suggestions |
| **`openframe-mcp`** | [`crates/openframe-mcp`](crates/openframe-mcp) | Localhost Streamable HTTP/SSE MCP server (`47361`), bearer token & origin checks, `--mcp-stdio` bridge, Claude Desktop config installer, diagnostic bundler |
| **`openframe-app`** | [`crates/openframe-app`](crates/openframe-app) | Tauri v2 desktop binary, native macOS menus, multi-window orchestration (`main`, `start`, `mirror`, `recbar`), async IPC command bridge (`openframe_invoke`), live MCP tool dispatcher |
| **Desktop UI** | [`assets/ui`](assets/ui) | Studio HTML/CSS/JS workspace with dual-deck synchronized preview, drag-and-trim timeline, waveform bars, color wheels, caption & MCP settings modals |
| **Resources** | [`resources`](resources) | 90 built-in `.opus` sound effects (`resources/sounds/builtin/`), 137 style presets, 4 HyperFrames recipes, provider & transcription catalogs, app icon |
| **Scripts** | [`scripts`](scripts) | macOS `.app` & `.dmg` packager ([`package-dmg.sh`](scripts/package-dmg.sh)) and CoreGraphics / CoreAudio showcase asset generators |

---

## Requirements & Environment

- **macOS 13.0+** (Apple Silicon recommended for `VideoToolbox` hardware encoding & Apple Vision APIs)
- **Rust toolchain** via [`rustup`](https://rustup.rs/)
- **FFmpeg & FFprobe** on `PATH` (e.g., `brew install ffmpeg`)
- **Swift CLI** (Xcode / Command Line Tools, used for Apple Vision face/person masks)

Optional environment overrides read by `openframe-core`:

| Variable | Purpose |
| :--- | :--- |
| `OPENFRAME_FFMPEG` | Custom path to the `ffmpeg` binary |
| `OPENFRAME_STYLES_DIR` | Custom style presets directory |
| `OPENFRAME_RECIPES_DIR` | Custom HyperFrames recipes directory |
| `OPENFRAME_VENDOR_DIR` | Custom vendor runtime directory |
| `OPENFRAME_TESSDATA_DIR` | Custom Tesseract OCR traineddata directory |

---

## Testing

```bash
cargo test --workspace
```

The workspace test suite covers all 6 crates (`openframe-project`, `openframe-core`,
`openframe-cut`, `openframe-ai`, `openframe-mcp`, `openframe-app`), including
byte-range protocol streaming, traversal path rejection, `.opn` roundtrips,
timeline NLE operations, `.cube` LUT generation, audio cross-correlation sync,
caption rendering, live authenticated MCP HTTP server calls, and an end-to-end
real-media pipeline integration suite (`e2e_real_media`).

---

## License

[MIT](LICENSE) © Halil UGUR
