# Openframe

**Openframe** is a native, pure-Rust + Tauri v2 non-linear desktop video editor for macOS, built for Apple Silicon GPU acceleration (`VideoToolbox`), programmable timelines, color grading, audio DSP, live captions, AI-assisted workflows, and Model Context Protocol (MCP) automation.

---

## Key Features

- **Native Multi-Track NLE**: Multi-track video (`V1`–`V3`) and audio (`A1`–`A3`) timeline editing with razor split, trim, slip, speed/stretch, reverse, freeze-frame, crossfades (`xfade`), ripple delete, gap closing, adjustment layers, nested sequences / compound clips, and multi-sequence support (`16:9`, `9:16` Reels/Shorts, `1:1`).
- **Atomic `.opn` Project Format**: JSON-based v1 project files (`OpnFile`) with atomic writes, portable relative & `opn-cache:` path normalization, per-sequence undo/redo history snapshots, and media bins.
- **Hardware-Accelerated Export**: Smooth 60 fps FFmpeg filtergraph compilation with Apple Silicon `h264_videotoolbox` / `hevc_videotoolbox`, cover frame extraction, and animated GIF export.
- **Color Grading & 3D LUTs**: 3-wheel lift/gamma/gain grading, exposure/contrast/saturation/temperature/vignette controls, automatic exposure/contrast analysis, and 33×33×33 `.cube` LUT generation & application.
- **Audio DSP & Built-In SFX Library**: Per-track EQ, high-pass filtering, noise gating, speech isolation, voice-triggered sidechain ducking (`sidechaincompress`), cross-correlation multicam audio sync, waveform peak extraction, procedural SFX synthesis, and 90+ bundled `.opus` sound effects.
- **Captions & Motion Graphics**: Word-timed captions with adaptive contrast pill/box rendering (`tiny-skia` + `ab_glyph`), SRT/VTT import & export, live `openframe-cap://` HTML preview sandbox, and HyperFrames animation cards.
- **Studio Windows & Screen Recorder**: Synchronized external Viewer (`#mirror`) window, floating Recorder Bar (`#recbar`) with AVFoundation device capture, picture-in-picture camera layouts, screen zoom keyframes, and pointer highlight overlays.
- **AI & Vision Pipeline (BYOK)**: API keys stored securely in the macOS Keychain via `keyring` (supports Anthropic, OpenAI, Google Gemini, xAI, MiniMax, Z.ai, OpenRouter, LM Studio, Ollama, and ElevenLabs), plus Apple Vision face detection and person segmentation masks.
- **Built-In MCP Server**: Streamable HTTP/SSE MCP server (`http://127.0.0.1:47361/mcp` with Bearer token auth) plus `--mcp-stdio` JSON-RPC 2.0 mode for AI coding clients (Claude Desktop, Claude Code, etc.).

---

## Workspace Architecture

Openframe is organized as a 6-crate Cargo workspace paired with a vanilla JS/CSS Tauri frontend:

| Component | Path | Responsibility |
| :--- | :--- | :--- |
| **`openframe-project`** | `crates/openframe-project` | `.opn` v1 schema, atomic load/save, relative & `opn-cache:` paths, undo/redo history, settings, recent projects, user libraries |
| **`openframe-core`** | `crates/openframe-core` | Tool discovery (`ffmpeg`/`ffprobe`), HTTP 206 byte-range `openframe-app://` & `openframe-cap://` protocols, probing, thumbnails, waveform peaks, proxies, scene detection, audio SFX catalog, incremental view diffing |
| **`openframe-cut`** | `crates/openframe-cut` | Timeline operations, multicam/PiP, `.cube` 3D LUT & color grading, audio DSP/ducking/sync, adaptive caption rendering, SRT/VTT, full FFmpeg export compiler |
| **`openframe-ai`** | `crates/openframe-ai` | OS Keychain secret storage, provider presets, beat detection, filler/retake/silence analysis, transcription, translation, TTS, visual clip indexing, highlight & B-roll suggestions |
| **`openframe-mcp`** | `crates/openframe-mcp` | Localhost Streamable HTTP/SSE MCP server (`47361`), bearer token & loopback security, `--mcp-stdio` bridge, Claude Desktop config installer, diagnostic bundler |
| **`openframe-app`** | `crates/openframe-app` | Tauri v2 desktop binary, native macOS menus, multi-window orchestration (`main`, `start`, `mirror`, `recbar`), async IPC bridge (`openframe_invoke`), live MCP tool dispatcher |
| **Desktop UI** | `assets/ui` | HTML/CSS/JS studio workspace, interactive canvas/playback sync, drag-and-trim timeline, color wheels, caption editor, MCP & AI settings |
| **Bundled Resources** | `resources` | Built-in `.opus` SFX library (`resources/sounds/builtin/`), animation recipes (`resources/recipes/`), style & transcription engine catalogs, provider presets, app icon |
| **Scripts** | `scripts` | macOS `.app` & `.dmg` packager (`package-dmg.sh`) and procedural showcase asset generators |

---

## Prerequisites

- **macOS 13.0+** (Apple Silicon recommended for `VideoToolbox` and Apple Vision frameworks)
- **Rust toolchain** via [`rustup`](https://rustup.rs/) (`cargo`, `rustc`)
- **FFmpeg & FFprobe** (e.g., `brew install ffmpeg`)
- **Swift CLI tools** (included with Xcode / Command Line Tools; used by `openframe-cut` Vision masks & sample synthesis)

---

## Quick Start

### 1. Run all tests across the workspace

```bash
cargo test --workspace
```

### 2. Launch the Desktop App in development mode

```bash
cargo run -p openframe-app
```

### 3. Build a release `.app` & `.dmg` bundle (macOS)

```bash
./scripts/package-dmg.sh
```

The distributable disk image will be created under `dist/Openframe-0.1.1-mac-arm64.dmg`.

### 4. Run end-to-end showcase examples

```bash
cargo run -p openframe-cut --example full_stack_showcase
cargo run -p openframe-cut --example directors_cut
cargo run -p openframe-cut --example short_film
```

---

## MCP Integration

When the desktop app runs, Openframe starts a local MCP HTTP/SSE endpoint bound to `127.0.0.1:47361` with an auto-generated 64-character hex Bearer token saved in the app data directory (`mcp.json`).

You can copy ready-to-use configurations directly from **Settings → MCP** inside the app, or connect Claude Code:

```bash
claude mcp add --transport http openframe http://127.0.0.1:47361/mcp \
  --header "Authorization: Bearer <YOUR_TOKEN>"
```

A headless JSON-RPC 2.0 stdio bridge is also available via:

```bash
openframe --mcp-stdio
```

---

## Environment Overrides

Optional environment variables supported by `openframe-core`:

- `OPENFRAME_FFMPEG` — custom path to the `ffmpeg` binary
- `OPENFRAME_STYLES_DIR` — custom styles directory
- `OPENFRAME_RECIPES_DIR` — custom recipes directory
- `OPENFRAME_VENDOR_DIR` — custom vendor assets directory
- `OPENFRAME_TESSDATA_DIR` — custom Tesseract OCR data directory
