# Матрица параметров: что куда доходит, а куда нет

Главный вопрос, на который отвечает этот файл: *почему одна и та же настройка
есть у Whisper, но отсутствует у GigaAM, и можно ли её добавить*.

Ответ коротко: параметры не «теряются» — каждая ветка вызывает отдельный скрипт со
своим набором флагов. GigaAM-ветка была добавлена позже Whisper и получила
минимальный CLI из четырёх аргументов. Технического запрета на расширение нет.

## Куда уходят настройки [код]

- Общие параметры распознавания упаковываются в
  `Settings::recognition_json()` (`desktop/src-tauri/src/settings.rs:534-552`):
  `condition_on_previous_text`, `repetition_penalty`, `no_speech_threshold`,
  `log_prob_threshold`, `compression_ratio_threshold`, `temperature`,
  `suppress_silence_hallucinations`, `vad_enabled`, `vad_min_silence_ms`,
  `hotword_limit`, `hotword_weight`.
- Файловая расшифровка: `state.rs:2146-2186` и `3099-3159` → `engine/transcribe_file.py:183-214`.
- Live: `state.rs:788-817`, `1220-1244`, `1259-1285` → `engine/engine.py:456-498`.
- «По голосам», Whisper + NeMo: `neo.rs:1402-1433,1502-1522` → `engine/diarize_whisper.py:132-154`.
- «По голосам», GigaAM: `neo.rs:1188-1287` → `engine/diarize_gigaam.py:116-122`.
- Groq: `state.rs:3030-3055,3310-3332` → `engine/transcribe_groq.py:239-256`.

## Таблица

Обозначения: **да** — передаётся в движок; **нет** — в этой ветке не передаётся;
**Rust** — применяется на стороне Rust после получения текста.

| Параметр | Дефолт [код] | Whisper: файл / live / «по голосам» | GigaAM «по голосам» | NeMo-диаризация | Groq | Есть UI [код] | Почему и что делать |
|---|---|---|---|---|---|---|---|
| `model` / `model_path` | `large-v3-turbo`, для диаризации `gigaam-v3-e2e-rnnt-Q8_0.gguf` (`settings.rs:473-474,515`) | да | да (`--asr-model`) | да | да (`--groq-model`) | да | Выбор модели разделён по вкладкам; это ожидаемо |
| `device` | `auto` (`settings.rs:428`) | да | **нет** — transcribe.cpp сам выбирает Vulkan | да, но не `neo_device`, а `active_device()` (`neo.rs:311-327`) | нет | **нет UI-контрола** (только подпись в `SettingsView.tsx:329`) | Для GigaAM нужен отдельный выбор бэкенда transcribe.cpp; для UI — добавить контрол, если понадобится ручной override |
| `compute_type` | `auto` (`settings.rs:429`) | да | **нет** | нет | нет | **нет UI-контрола** | Kванты GigaAM задаются выбором файла весов, а не строкой compute type. После добавления ONNX-вариантов это станет выбором «точность» |
| `language` | `auto` (`settings.rs:422,518`) | да; `auto` → `""` автодетект | да; `auto`/пусто → `ru` (`neo.rs:1209-1212`) | да; `auto` → `""` (`neo.rs:1444-1446`) | да | да | GigaAM v3 — только русский; `language` там почти не влияет на текст [библиотека] |
| `hotwords`, `hotword_limit`, `hotword_weight` | `[]`, 100, 1 (`settings.rs:444,456-457`) | да, но через `initial_prompt` — нативного `hotwords=` в `model.transcribe` нет (`engine.py:287-303`) | **нет** | да (`diarize_whisper.py:1508-1510`) | только `groq_use_hotwords` | да | Для GigaAM можно добавить тот же промптовый механизм; это отдельный пункт, не «невозможно» |
| `initial_prompt` | `""` (`settings.rs:446`) | да | **нет** | да | да как `prompt` | да | Самый простой кандидат на проброс в GigaAM-ветку |
| `temperature` | `"0.0"` (`settings.rs:452`) | да, с ladder fallback (`engine.py:56-70`) | **нет** | да | да | да | transcribe.cpp не имеет этого флага; только через новый слой декодирования |
| `condition_on_previous_text` | `false` (`settings.rs:447`) | да; в live принудительно `false` (`state.rs:814-816`) | **нет** | да | нет | да | Live-override сделан намеренно; в GigaAM-ветке параметр не определён |
| `repetition_penalty`, `no_speech_threshold`, `log_prob_threshold`, `compression_ratio_threshold` | 1.2 / 0.72 / −1.0 / 2.4 (`settings.rs:448-451`) | да | **нет** | да | нет | да | Это флаги faster-whisper; у transcribe.cpp других names. Переносить бессмысленно, пока не появится аналог |
| `suppress_silence_hallucinations` | `true` (`settings.rs:453`) | да; включает `word_timestamps=True` + `hallucination_silence_threshold=2.0` | **нет** | да | нет | да | Для GigaAM вместо этого планируется word-level stitch |
| `vad_enabled`, `vad_min_silence_ms` | `true`, 500 (`settings.rs:454-455`) | да (`vad_filter`, `vad_parameters`) | **нет** | да в CLI, но в нативном `RecogniserConfig.vad` — null (`neo.rs:447`) | нет | да | Ключевой разрыв с GigaAMGUI.Делаем переключаемый `chunking_mode`, не хардкод [план] |
| `num_speakers` / `speakers` | отсутствует | нет | **нет** | нет | нет | **нет** | Заявлен в `docs/02-api-and-settings.md:100`, но не читается в `local_api.rs:736-858` и нет ни в одном Python CLI. Приоритетная добавка [план] |
| `speaker_names` | `[]` (`settings.rs:529`) | Rust: `apply_speaker_names` (`neo.rs:57,1100,1299,1547`) | Rust | Rust | — | да (`DiarizeView.tsx:613-624`) | Это переименование, а не число спикеров; оставляем как отдельную функцию |
| `format`, таймкоды, перевод, имя файла | `txt`, `false`, `en` (`settings.rs:517-528`) | Rust | Rust | Rust | Rust | да | Общий слой вывода, для всех веток одинаковый |
| `engine` | заявлен в документации | — | — | — | — | нет | Маршрутизация идёт по ID ASR-модели (`neo.rs:1003-1019`) и `isWhisperAsr()` в UI (`DiarizeView.tsx:386-397`), а не по полю запроса |

## Выводы

1. **Больше всего не проброшено в GigaAM-ветку:** VAD, word timestamps,
   `num_speakers`, prompt/hotwords. Первые три и есть причина разрыва с GigaAMGUI.
2. **Не всё нужно пробрасывать.** `temperature` и `compression_ratio_threshold`
   имеют смысл только внутри faster-whisper; у transcribe.cpp нет таких флагов.
3. **Порядок добавления [план]:** `num_speakers` → `chunking_mode` + VAD →
   word-level merge → опциональные ONNX-веса. После каждого шага — замер WER/CER
   и числа спикеров.
4. UI-дыры, которые стоит запомнить: нет контрола `compute_type` и
   `neo_device`; `engine` в API не работает. Это отдельный бэклог, не часть
   GigaAM-правки.
