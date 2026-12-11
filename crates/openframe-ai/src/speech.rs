use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptWord {
    pub text: String,
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FillerMatch {
    pub index: usize,
    pub word: String,
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RetakeMatch {
    pub first_start_s: f64,
    pub first_end_s: f64,
    pub kept_start_s: f64,
    pub phrase: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BeatMarker {
    pub time_s: f64,
    pub strength: f64,
}

const FILLERS_TR: &[&str] = &["ıı", "ııı", "ee", "eee", "şey", "yani", "işte", "falan", "filan", "hı"];
const FILLERS_EN: &[&str] = &["uh", "um", "umm", "uhh", "erm", "like", "you know", "basically", "actually"];

fn clean_token(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// Identifies Turkish and English speech filler words for automatic timeline removal.
pub fn detect_fillers(words: &[TranscriptWord], lang: &str) -> Vec<FillerMatch> {
    let dict = if lang == "tr" { FILLERS_TR } else { FILLERS_EN };
    let mut matches = Vec::new();
    for (idx, w) in words.iter().enumerate() {
        let tok = clean_token(&w.text);
        if dict.contains(&tok.as_str()) || FILLERS_TR.contains(&tok.as_str()) || FILLERS_EN.contains(&tok.as_str()) {
            matches.push(FillerMatch {
                index: idx,
                word: w.text.clone(),
                start_s: w.start_s,
                end_s: w.end_s,
            });
        }
    }
    matches
}

/// Detects consecutive repeated phrases (false starts / retakes) so earlier takes can be trimmed.
pub fn detect_retakes(words: &[TranscriptWord]) -> Vec<RetakeMatch> {
    let mut retakes = Vec::new();
    if words.len() < 4 {
        return retakes;
    }
    for i in 0..words.len() - 3 {
        let a1 = clean_token(&words[i].text);
        let a2 = clean_token(&words[i + 1].text);
        let b1 = clean_token(&words[i + 2].text);
        let b2 = clean_token(&words[i + 3].text);
        if !a1.is_empty() && a1 == b1 && a2 == b2 {
            retakes.push(RetakeMatch {
                first_start_s: words[i].start_s,
                first_end_s: words[i + 1].end_s,
                kept_start_s: words[i + 2].start_s,
                phrase: format!("{} {}", words[i].text, words[i + 1].text),
            });
        }
    }
    retakes
}

/// Pure onset peak picker over 10ms RMS energy windows (`window_hop_s = 0.01s`).
pub fn pick_beat_onsets_from_pcm(samples: &[i16], sample_rate: usize, min_gap_s: f64) -> Vec<BeatMarker> {
    if samples.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let hop = (sample_rate / 100).max(1); // 10ms windows
    let mut rms: Vec<f64> = Vec::with_capacity(samples.len() / hop + 1);
    for chunk in samples.chunks(hop) {
        let sum_sq: f64 = chunk.iter().map(|&s| (s as f64 / 32768.0).powi(2)).sum();
        rms.push((sum_sq / chunk.len() as f64).sqrt());
    }
    if rms.len() < 8 {
        return Vec::new();
    }

    let max_rms = rms.iter().cloned().fold(0.0f64, f64::max).max(1e-6);
    let mut beats = Vec::new();
    let mut last_beat_t = -min_gap_s;

    for i in 4..rms.len() - 1 {
        let prev_avg = (rms[i - 4] + rms[i - 3] + rms[i - 2] + rms[i - 1]) * 0.25;
        let flux = rms[i] - prev_avg;
        let t = i as f64 * (hop as f64 / sample_rate as f64);
        if flux > max_rms * 0.11 && rms[i] >= rms[i + 1] && (t - last_beat_t) >= min_gap_s {
            beats.push(BeatMarker {
                time_s: (t * 100.0).round() / 100.0,
                strength: (rms[i] / max_rms).clamp(0.0, 1.0),
            });
            last_beat_t = t;
        }
    }
    beats
}

/// Extracts mono 16kHz PCM from `audio_path` via FFmpeg and detects musical beat onsets.
pub async fn detect_audio_beats(
    ffmpeg_bin: &Path,
    audio_path: &Path,
    min_gap_s: f64,
) -> Result<Vec<BeatMarker>, String> {
    let out = Command::new(ffmpeg_bin)
        .args(["-i"])
        .arg(audio_path)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg for beat analysis: {e}"))?;
    if !out.status.success() {
        return Err("FFmpeg beat extraction failed".into());
    }
    let samples: Vec<i16> = out
        .stdout
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    Ok(pick_beat_onsets_from_pcm(&samples, 16000, min_gap_s.max(0.25)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_fillers_retakes_and_synthetic_beats() {
        let words = vec![
            TranscriptWord { text: "Bugün".into(), start_s: 0.0, end_s: 0.4 },
            TranscriptWord { text: "yani".into(), start_s: 0.4, end_s: 0.7 },
            TranscriptWord { text: "yeni".into(), start_s: 0.8, end_s: 1.0 },
            TranscriptWord { text: "proje".into(), start_s: 1.0, end_s: 1.3 },
            TranscriptWord { text: "yeni".into(), start_s: 1.4, end_s: 1.6 },
            TranscriptWord { text: "proje".into(), start_s: 1.6, end_s: 1.9 },
        ];
        let fillers = detect_fillers(&words, "tr");
        assert_eq!(fillers.len(), 1);
        assert_eq!(fillers[0].word, "yani");

        let retakes = detect_retakes(&words);
        assert_eq!(retakes.len(), 1);
        assert_eq!(retakes[0].phrase, "yeni proje");

        // 2 seconds @ 8kHz with sharp impulses at 0.5s and 1.5s
        let mut pcm = vec![0i16; 16000];
        for i in 0..240 {
            pcm[4000 + i] = 24000;
            pcm[12000 + i] = 24000;
        }
        let beats = pick_beat_onsets_from_pcm(&pcm, 8000, 0.4);
        assert!(beats.len() >= 2, "expected >=2 beats, got {beats:?}");
        assert!((beats[0].time_s - 0.5).abs() < 0.05);
        assert!((beats[1].time_s - 1.5).abs() < 0.05);
    }
}
