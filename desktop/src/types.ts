export interface Settings {
  model: string;
  model_storage: string;
  model_storage_dir: string;
  device: string;
  compute_type: string;
  microphone: string;
  hotwords: string[];
  exclusions: string[];
  initial_prompt: string;
  language: string;
  ui_language: string;
  input_method: string;
  hold_key: string;
  toggle_key: string;
  translate_hold_key: string;
  translate_toggle_key: string;
  translate_to: string;
  theme: string;
  auto_start: boolean;
  auto_start_tray: boolean;
  show_overlay: boolean;
  overlay_position: string;
  overlay_bg_color: string;
  overlay_bg_opacity: number;
  condition_on_previous_text: boolean;
  repetition_penalty: number;
  no_speech_threshold: number;
  log_prob_threshold: number;
  compression_ratio_threshold: number;
  temperature: string;
  suppress_silence_hallucinations: boolean;
  vad_enabled: boolean;
  vad_min_silence_ms: number;
  hotword_limit: number;
  hotword_weight: number;
  groq_prompt_mode: string;
  groq_use_hotwords: boolean;
  groq_temperature: number;
  groq_language: string;
  github_link: string;
  vk_link: string;
  auto_clear_on_start: boolean;
  auto_clear_days: number;
  groq_api_key: string;
  enabled_models: string[];
  export_include_groq_key: boolean;
  default_model: string;
  transcribe_model: string;
  transcribe_format: string;
  transcribe_language: string;
  transcribe_translate: boolean;
  transcribe_translate_to: string;
  transcribe_keep_original: boolean;
  transcribe_keep_temp_wav: boolean;
  transcribe_output_dir: string;
  transcribe_output_locked: boolean;
  transcribe_additional_open: boolean;
  transcribe_translate_open: boolean;
  transcribe_name_prefix: string;
  transcribe_name_suffix: string;
  /** Download limit for pasted URLs, GiB; 0 = unlimited. */
  url_download_limit_gb: number;
  realtime_model: string;
  transcribe_merge: boolean;
  transcribe_merge_filenames: boolean;
  transcribe_merge_keep_separate: boolean;
  last_view: string;
  persist_resets: string[];
  api_enabled: boolean;
  api_http_enabled: boolean;
  api_http_port: number;
  api_http_token: string;
  api_use_hotwords: boolean;
  api_use_initial_prompt: boolean;
  api_use_groq_key: boolean;
  api_model: string;
  live_mic: string;
  live_keep_dictation: boolean;
  live_pause_sec: number;
  live_paragraph: boolean;
  live_engine: string;
  neo_device: string;
  neo_model: string;
  neo_diarize: boolean;
  live_model: string;
  live_language: string;
  live_format: string;
  live_with_time: boolean;
  live_translate: boolean;
  live_translate_to: string;
  live_save_dir: string;
  diarize_asr_model: string;
  diarize_model: string;
  diarize_format: string;
  diarize_language: string;
  diarize_translate: boolean;
  diarize_translate_to: string;
  diarize_keep_original: boolean;
  diarize_output_dir: string;
  diarize_output_locked: boolean;
  diarize_translate_open: boolean;
  diarize_additional_open: boolean;
  /** Hidden by default; the «Заново» button in «По голосам» is rarely needed. */
  diarize_show_retry: boolean;
  diarize_name_prefix: string;
  diarize_name_suffix: string;
  diarize_speaker_names: string[];
  /** Persisted decisions for auxiliary prompts ("cuda_addon": "never", ...). */
  prompt_flags: Record<string, string>;
}

export interface AccelerationPrompt {
  show: boolean;
  kind?: string;
  gpu?: string;
  vendor?: string;
  vram_mb?: number;
  size_mb?: number;
}

export interface HistoryEntry {
  id: string;
  text: string;
  language: string | null;
  chars: number;
  chars_per_sec: number;
  asr_ms: number;
  audio_duration: number;
  model: string;
  created_at: number;
  session_id: number;
  has_audio: boolean;
  error: string | null;
  source_text?: string | null;
  task?: string | null;
  translate_to?: string | null;
}

export interface HistoryStore {
  entries: HistoryEntry[];
}

export interface EngineStatus {
  gpu: string;
  gpu_vendor: string;
  vram_mb: number;
  cuda_ready: boolean;
  loading: boolean;
  device: string;
  model: string;
  recording: boolean;
}

export interface AppState {
  settings: Settings;
  history: HistoryStore;
  status: EngineStatus;
}

export interface TranscriptionResult {
  entry: HistoryEntry | null;
  error: string | null;
}
