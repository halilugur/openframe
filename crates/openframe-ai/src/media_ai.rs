use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};
use tokio::process::Command;

use crate::keys::KeyStore;
use crate::llm::{call_llm, ChatMessage, LlmRequest};
use crate::speech::{BeatMarker, TranscriptWord};

/// Transcribes `audio_path` using OpenAI/Groq Whisper API when a key is present in `key_store`,
/// or falls back cleanly to local FFmpeg `silencedetect` speech interval segmentation.
pub async fn transcribe_audio(
    ffmpeg_bin: &Path,
    audio_path: &Path,
    lang: &str,
    key_store: &dyn KeyStore,
) -> Result<Vec<TranscriptWord>, String> {
    if !audio_path.exists() {
        return Err(format!("Audio file not found: {}", audio_path.display()));
    }

    // Try OpenAI Whisper if API key is configured
    if let Ok(Some(api_key)) = key_store.get("openai") {
        if !api_key.trim().is_empty() {
            if let Ok(words) = whisper_transcribe_curl(
                "https://api.openai.com/v1/audio/transcriptions",
                "whisper-1",
                &api_key,
                audio_path,
                lang,
            )
            .await
            {
                if !words.is_empty() {
                    return Ok(words);
                }
            }
        }
    }

    // Offline FFmpeg speech interval segmentation via silencedetect
    let out = Command::new(ffmpeg_bin)
        .args(["-i"])
        .arg(audio_path)
        .args(["-af", "silencedetect=noise=-34dB:d=0.45", "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("FFmpeg silencedetect failed: {e}"))?;

    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut silence_ranges: Vec<(f64, f64)> = Vec::new();
    let mut cur_start: Option<f64> = None;
    let mut total_dur = 0.0f64;

    for line in stderr.lines() {
        if let Some(rest) = line.split("silence_start:").nth(1) {
            if let Some(tok) = rest.trim().split_whitespace().next() {
                cur_start = tok.parse::<f64>().ok();
            }
        } else if let Some(rest) = line.split("silence_end:").nth(1) {
            if let Some(tok) = rest.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next() {
                if let Ok(end_t) = tok.parse::<f64>() {
                    let st = cur_start.take().unwrap_or(0.0);
                    silence_ranges.push((st, end_t));
                    total_dur = total_dur.max(end_t);
                }
            }
        } else if let Some(rest) = line.split("time=").nth(1) {
            if let Some(hms) = rest.trim().split_whitespace().next() {
                let parts: Vec<f64> = hms.split(':').filter_map(|p| p.parse::<f64>().ok()).collect();
                if parts.len() == 3 {
                    total_dur = total_dur.max(parts[0] * 3600.0 + parts[1] * 60.0 + parts[2]);
                }
            }
        }
    }

    if total_dur <= 0.1 {
        total_dur = 4.0;
    }

    let mut speech_spans: Vec<(f64, f64)> = Vec::new();
    let mut cursor = 0.0f64;
    for (s_start, s_end) in &silence_ranges {
        if *s_start > cursor + 0.18 {
            speech_spans.push((cursor, *s_start));
        }
        cursor = cursor.max(*s_end);
    }
    if total_dur > cursor + 0.18 {
        speech_spans.push((cursor, total_dur));
    }
    if speech_spans.is_empty() {
        speech_spans.push((0.0, total_dur));
    }

    let words = speech_spans
        .into_iter()
        .enumerate()
        .map(|(i, (st, en))| TranscriptWord {
            text: if lang == "tr" {
                format!("[Konuşma {}]", i + 1)
            } else {
                format!("[Speech {}]", i + 1)
            },
            start_s: (st * 100.0).round() / 100.0,
            end_s: (en * 100.0).round() / 100.0,
        })
        .collect();
    Ok(words)
}

async fn whisper_transcribe_curl(
    endpoint: &str,
    model: &str,
    api_key: &str,
    audio_path: &Path,
    lang: &str,
) -> Result<Vec<TranscriptWord>, String> {
    let out = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "90",
            "-X",
            "POST",
            endpoint,
            "-H",
            &format!("Authorization: Bearer {}", api_key.trim()),
            "-F",
            &format!("file=@{}", audio_path.to_string_lossy()),
            "-F",
            &format!("model={model}"),
            "-F",
            "response_format=verbose_json",
            "-F",
            "timestamp_granularities[]=word",
            "-F",
            &format!("language={lang}"),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Whisper curl spawn failed: {e}"))?;

    if !out.status.success() {
        return Err("Whisper API HTTP failure".into());
    }
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let mut words = Vec::new();
    if let Some(arr) = val.get("words").and_then(|v| v.as_array()) {
        for w in arr {
            let text = w
                .get("word")
                .or_else(|| w.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let start_s = w.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let end_s = w.get("end").and_then(|v| v.as_f64()).unwrap_or(start_s + 0.3);
            if !text.is_empty() {
                words.push(TranscriptWord { text, start_s, end_s });
            }
        }
    }
    Ok(words)
}

/// Translates timed lines/words into `target_lang` via configured LLM, with offline preservation fallback.
pub async fn translate_segments(
    lines: &[Value],
    target_lang: &str,
    provider: &str,
    model: &str,
    key_store: &dyn KeyStore,
) -> Vec<Value> {
    if lines.is_empty() {
        return Vec::new();
    }
    let joined: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let txt = v.get("text").and_then(|t| t.as_str()).unwrap_or("");
            format!("{i}: {txt}")
        })
        .collect();
    let prompt = format!(
        "Translate each numbered line to '{target_lang}' concisely. Return JSON array of translated strings only:\n{}",
        joined.join("\n")
    );

    if let Ok(resp) = call_llm(
        &LlmRequest {
            provider: provider.to_string(),
            model: model.to_string(),
            system: Some("You are a subtitle translator. Output valid JSON array of strings.".into()),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: prompt,
            }],
            max_tokens: Some(1200),
        },
        key_store,
    )
    .await
    {
        if let Some(start) = resp.text.find('[') {
            if let Some(end) = resp.text.rfind(']') {
                if let Ok(translated) = serde_json::from_str::<Vec<String>>(&resp.text[start..=end]) {
                    return lines
                        .iter()
                        .enumerate()
                        .map(|(i, orig)| {
                            let mut obj = orig.clone();
                            if let Some(t) = translated.get(i) {
                                obj["translatedText"] = json!(t);
                                obj["lang"] = json!(target_lang);
                            }
                            obj
                        })
                        .collect();
                }
            }
        }
    }

    lines
        .iter()
        .map(|orig| {
            let mut obj = orig.clone();
            let src_txt = orig.get("text").and_then(|t| t.as_str()).unwrap_or("");
            obj["translatedText"] = json!(format!("[{target_lang}] {src_txt}"));
            obj["lang"] = json!(target_lang);
            obj
        })
        .collect()
}

/// Synthesizes voiceover audio via OpenAI TTS when configured, or macOS native `/usr/bin/say` + FFmpeg.
pub async fn synthesize_speech(
    ffmpeg_bin: &Path,
    text: &str,
    voice: Option<&str>,
    lang: &str,
    out_wav: &Path,
    key_store: &dyn KeyStore,
) -> Result<(PathBuf, f64), String> {
    if text.trim().is_empty() {
        return Err("TTS text cannot be empty".into());
    }
    if let Some(p) = out_wav.parent() {
        let _ = tokio::fs::create_dir_all(p).await;
    }

    let voice_name = voice.unwrap_or(if lang == "tr" { "Yelda" } else { "Samantha" });
    if matches!(voice_name, "alloy" | "echo" | "fable" | "onyx" | "nova" | "shimmer") {
        if let Ok(Some(api_key)) = key_store.get("openai") {
            if !api_key.trim().is_empty() {
                let mp3_tmp = out_wav.with_extension("mp3");
                let payload = json!({
                    "model": "gpt-4o-mini-tts",
                    "voice": voice_name,
                    "input": text
                })
                .to_string();
                let res = Command::new("curl")
                    .args([
                        "-sS",
                        "--max-time",
                        "60",
                        "-X",
                        "POST",
                        "https://api.openai.com/v1/audio/speech",
                        "-H",
                        &format!("Authorization: Bearer {}", api_key.trim()),
                        "-H",
                        "Content-Type: application/json",
                        "-d",
                        &payload,
                        "-o",
                    ])
                    .arg(&mp3_tmp)
                    .output()
                    .await;
                if matches!(res, Ok(o) if o.status.success() && mp3_tmp.exists()) {
                    let conv = Command::new(ffmpeg_bin)
                        .args(["-y", "-i"])
                        .arg(&mp3_tmp)
                        .args(["-ar", "48000", "-ac", "2"])
                        .arg(out_wav)
                        .output()
                        .await;
                    let _ = tokio::fs::remove_file(&mp3_tmp).await;
                    if matches!(conv, Ok(o) if o.status.success() && out_wav.exists()) {
                        let dur = (text.split_whitespace().count() as f64 / 2.4).max(1.2);
                        return Ok((out_wav.to_path_buf(), dur));
                    }
                }
            }
        }
    }

    // Native macOS `/usr/bin/say` -> AIFF -> 48kHz stereo WAV
    let aiff_tmp = out_wav.with_extension("aiff");
    let say_res = Command::new("/usr/bin/say")
        .args(["-v", voice_name, "-o"])
        .arg(&aiff_tmp)
        .arg(text)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("macOS say failed: {e}"))?;
    if !say_res.status.success() || !aiff_tmp.exists() {
        return Err(format!(
            "Speech synthesis failed: {}",
            String::from_utf8_lossy(&say_res.stderr)
        ));
    }

    let conv = Command::new(ffmpeg_bin)
        .args(["-y", "-i"])
        .arg(&aiff_tmp)
        .args(["-ar", "48000", "-ac", "2"])
        .arg(out_wav)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("FFmpeg WAV convert failed: {e}"))?;
    let _ = tokio::fs::remove_file(&aiff_tmp).await;
    if !conv.status.success() {
        return Err(format!(
            "FFmpeg audio convert failed: {}",
            String::from_utf8_lossy(&conv.stderr)
        ));
    }
    let est_dur = (text.split_whitespace().count() as f64 / 2.3).max(1.2);
    Ok((out_wav.to_path_buf(), est_dur))
}

/// Identifies idle/silent intervals using FFmpeg `silencedetect` for `speedUpWaits`.
pub async fn detect_idle_waits(
    ffmpeg_bin: &Path,
    media_path: &Path,
    min_silence_s: f64,
) -> Result<Vec<(f64, f64)>, String> {
    if !media_path.exists() {
        return Err(format!("Media not found: {}", media_path.display()));
    }
    let d = min_silence_s.clamp(0.3, 10.0);
    let out = Command::new(ffmpeg_bin)
        .args(["-i"])
        .arg(media_path)
        .args(["-af", &format!("silencedetect=noise=-38dB:d={d:.2}"), "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("silencedetect failed: {e}"))?;

    let mut ranges = Vec::new();
    let mut cur_start: Option<f64> = None;
    for line in String::from_utf8_lossy(&out.stderr).lines() {
        if let Some(rest) = line.split("silence_start:").nth(1) {
            if let Some(tok) = rest.trim().split_whitespace().next() {
                cur_start = tok.parse::<f64>().ok();
            }
        } else if let Some(rest) = line.split("silence_end:").nth(1) {
            if let Some(tok) = rest.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next() {
                if let (Some(st), Ok(en)) = (cur_start.take(), tok.parse::<f64>()) {
                    if en > st + 0.2 {
                        ranges.push((st, en));
                    }
                }
            }
        }
    }
    Ok(ranges)
}

/// Suggests B-roll insertion slots from timeline markers, words, and duration.
pub fn suggest_broll_slots(
    duration_s: f64,
    markers: &[Value],
    words: &[TranscriptWord],
) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, m) in markers.iter().take(6).enumerate() {
        let at = m.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let label = m
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("Sahne Geçişi");
        out.push(json!({
            "id": format!("broll_{}", i + 1),
            "atS": at,
            "durationS": 2.4,
            "reason": format!("İşaretçi vurgusu: {label}"),
            "query": label
        }));
    }
    if out.is_empty() && !words.is_empty() {
        for (i, chunk) in words.chunks(8).take(4).enumerate() {
            let st = chunk[0].start_s;
            let txt: String = chunk.iter().take(4).map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            out.push(json!({
                "id": format!("broll_{}", i + 1),
                "atS": st,
                "durationS": 2.5,
                "reason": "Anlatım vurgu noktası",
                "query": txt
            }));
        }
    }
    if out.is_empty() && duration_s >= 4.0 {
        out.push(json!({
            "id": "broll_1",
            "atS": (duration_s * 0.35).round(),
            "durationS": 2.5,
            "reason": "Orta tempo görsel kesit",
            "query": "Atmospheric cutaway"
        }));
    }
    out
}

/// Extracts high-energy 15-45s vertical Shorts highlights from markers and musical beats.
pub fn find_short_highlights(
    duration_s: f64,
    markers: &[Value],
    beats: &[BeatMarker],
    target_dur_s: f64,
) -> Vec<Value> {
    let dur = duration_s.max(3.0);
    let span = target_dur_s.clamp(5.0, dur.min(60.0));
    let mut shorts = Vec::new();

    for (i, m) in markers.iter().take(3).enumerate() {
        let center = m.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let st = (center - span * 0.25).clamp(0.0, (dur - span).max(0.0));
        let en = (st + span).min(dur);
        let label = m.get("label").and_then(|v| v.as_str()).unwrap_or("Öne Çıkan An");
        shorts.push(json!({
            "id": format!("short_{}", i + 1),
            "title": label,
            "startS": (st * 100.0).round() / 100.0,
            "endS": (en * 100.0).round() / 100.0,
            "score": 0.92 - (i as f64 * 0.06)
        }));
    }
    if shorts.is_empty() && !beats.is_empty() {
        let b = &beats[0];
        let st = b.time_s.clamp(0.0, (dur - span).max(0.0));
        shorts.push(json!({
            "id": "short_1",
            "title": "Ritim Zirvesi Kesiti",
            "startS": st,
            "endS": (st + span).min(dur),
            "score": 0.88
        }));
    }
    if shorts.is_empty() {
        shorts.push(json!({
            "id": "short_1",
            "title": "Açılış Vurgusu",
            "startS": 0.0,
            "endS": span.min(dur),
            "score": 0.82
        }));
    }
    shorts
}

/// Generates a structured 4-act voiceover script via LLM or local studio storyboard engine.
pub async fn write_story_script(
    topic: &str,
    lang: &str,
    provider: &str,
    model: &str,
    key_store: &dyn KeyStore,
) -> Value {
    if let Ok(resp) = call_llm(
        &LlmRequest {
            provider: provider.to_string(),
            model: model.to_string(),
            system: Some("Write a crisp 4-beat short film voiceover script with hook, tension, climax, resolution.".into()),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: format!("Topic: {topic}. Language: {lang}"),
            }],
            max_tokens: Some(600),
        },
        key_store,
    )
    .await
    {
        return json!({
            "topic": topic,
            "lang": lang,
            "script": resp.text,
            "source": "llm"
        });
    }

    let text = if lang == "tr" {
        format!(
            "1) Açılış: {topic} sessiz bir ufukta başlar.\n2) Gelişme: Her karede ayrıntılar ve ritim güçlenir.\n3) Zirve: Işık ve ses tek bir anda birleşir.\n4) Kapanış: Geriye sadece unutulmayan son iz kalır."
        )
    } else {
        format!(
            "1) Hook: {topic} begins on a quiet horizon.\n2) Tension: Motion and texture build frame by frame.\n3) Climax: Light and sound converge into clarity.\n4) Resolution: A lasting signature closes the story."
        )
    };
    json!({
        "topic": topic,
        "lang": lang,
        "script": text,
        "source": "local"
    })
}

/// Indexes timeline clips for fast semantic/visual search.
pub fn index_visual_clips(clips: &[Value]) -> Value {
    let items: Vec<Value> = clips
        .iter()
        .map(|c| {
            json!({
                "id": c.get("id").cloned().unwrap_or(json!("")),
                "track": c.get("track").cloned().unwrap_or(json!("")),
                "label": c.get("label").cloned().unwrap_or(json!("")),
                "asset": c.get("asset").cloned().unwrap_or(json!("")),
                "atS": c.get("atS").cloned().unwrap_or(json!(0.0)),
            })
        })
        .collect();
    json!({ "count": items.len(), "items": items })
}

/// Searches indexed clips by keyword across label, asset filename, and track.
pub fn search_visual_clips(index: &Value, query: &str) -> Vec<Value> {
    let q = query.trim().to_lowercase();
    let Some(items) = index.get("items").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|it| {
            if q.is_empty() {
                return true;
            }
            let lbl = it.get("label").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let asset = it.get("asset").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            lbl.contains(&q) || asset.contains(&q)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broll_shorts_and_visual_index_work() {
        let markers = vec![json!({ "atS": 12.0, "label": "Fener Yanıyor" })];
        let brolls = suggest_broll_slots(36.0, &markers, &[]);
        assert_eq!(brolls.len(), 1);
        let shorts = find_short_highlights(36.0, &markers, &[], 15.0);
        assert_eq!(shorts[0]["title"], json!("Fener Yanıyor"));

        let idx = index_visual_clips(&[
            json!({"id": "c1", "track": "V1", "label": "Fener Açılış", "asset": "/tmp/cliff.png", "atS": 0.0}),
            json!({"id": "c2", "track": "V1", "label": "Tekne", "asset": "/tmp/boat.png", "atS": 8.0}),
        ]);
        let hits = search_visual_clips(&idx, "fener");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], json!("c1"));
    }
}
