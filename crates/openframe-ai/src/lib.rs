pub mod assistant;
pub mod keys;
pub mod llm;
pub mod media_ai;
pub mod providers;
pub mod speech;

pub use assistant::{plan_assistant_turn, AssistantAction, AssistantReply};
pub use keys::{is_valid_key_name, KeyError, KeyStore, MemoryKeyStore, OsKeyStore, KEYCHAIN_SERVICE, KEY_NAMES};
pub use llm::{call_llm, test_provider, ChatMessage, LlmRequest, LlmResponse};
pub use media_ai::{
    detect_idle_waits, find_short_highlights, index_visual_clips, search_visual_clips,
    suggest_broll_slots, synthesize_speech, transcribe_audio, translate_segments,
    write_story_script,
};
pub use providers::{list_providers_view, load_provider_catalog, models_for_provider, ProviderPreset};
pub use speech::{
    detect_audio_beats, detect_fillers, detect_retakes, pick_beat_onsets_from_pcm, BeatMarker,
    FillerMatch, RetakeMatch, TranscriptWord,
};
