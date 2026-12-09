# Семейство NeMo: Parakeet, Sortformer v2, Nemotron

Статус: модели установлены и используются в ветках «По голосам» и Live;
спецификация составлена 29.11.2026.

## Модели [код: `engine/modules.json`]

| id | Файл | Размер | Лицензия | Назначение из реестра |
|---|---|---:|---|---|
| `parakeet-v3` | `parakeet-tdt-0.6b-v3.q8_0.gguf` | 713 975 456 Б | CC-BY-4.0 | Предыдущая основная ASR для «По голосам» (`modules.json:64-79`) |
| `sortformer-v2` | `diar_streaming_sortformer_4spk-v2.q8_0.gguf` | 147 075 776 Б | CC-BY-4.0 | Диаризация для Parakeet/Whisper через nemo-speech.exe; 17/17 реплик на тестовом аудио (`80-95`) |
| `nemotron-asr` | `nemotron-3.5-asr-streaming-0.6b.q8_0.gguf` | 742 090 464 Б | OpenMDW-1.1 | Live-режим; для расшифровки двух голосов не рекомендуется (`96-111`) |
| `nemotron-diar` | `Nemotron-3-Diarization.q8_0.gguf` | 107 012 128 Б | OpenMDW-1.1 | Альтернативная диаризация; 21 реплика вместо 17 — хуже Sortformer (`112-127`) |

Рантаймы: `nemo-runtime-cpu` 8 700 000 Б и `nemo-runtime-cuda`
508 400 000 Б, обе Apache-2.0 (`modules.json:128-163`).

## Что умеет рантайм [библиотека]

NeMo-Speech.cpp 0.3.0 — официальный C++/ggml рантайм NVIDIA:

- ASR: Nemotron 3.5 ASR Streaming 0.6B, Parakeet TDT 0.6B v3, Parakeet CTC 1.1B;
- диаризация: Sortformer 4spk v2 и Nemotron 3 Diarization, отдельно или вместе с ASR;
- word timestamps и speaker labels включаются вместе с `diarize`
  (`docs/cli.md:161-169`); V2 — до 4 спикеров, V3 — до 8;
- `max_speaker_count` — deprecated compatibility field, **ignored**
  (`docs/api.md:54,200`): ёмкость определяется загруженной моделью Sortformer;
- есть Silero VAD, punctuation, endpointing.

## Как интегрировано у нас [код]

- Пути: `neo_root() = exe_dir/engine/neo` (`neo.rs:274-276`), C-библиотека
  `neo/bin/{cpu|cuda}/bin/nemo_speech_asr_c.dll` (`278-285`), CLI
  `nemo-speech.exe` (`1011,1396`), модели в `neo/diarize/` (`302-308`).
- Устройство берётся из `active_device()` (`neo.rs:311-327`), а **не** из
  `settings.neo_device`.
- `EndpointingConfig { enable: true, vad_based: false, stop_history_eou_ms: 800 }`
  (`neo.rs:416-421`); `RecogniserConfig.vad` не задан (`447`).
- `DiarConfig`: `chunk_frames:0`, `right_context_frames:0`,
  `left_context_frames:-1`, `fifo_frames:0`, `spkcache_frames:0`,
  `update_period_frames:0` (`neo.rs:422-440`).
- `opts.enable_word_time_offsets = diarize`, `opts.enable_speaker_diarization =
  diarize` (`neo.rs:469-481`).
- `RecognitionOptions.max_speaker_count` объявлен (`neo.rs:212`), но нигде не
  заполняется.
- Маршрутизация по ID модели: `neo.rs:1003-1019` и `isWhisperAsr()` в
  `DiarizeView.tsx:386-397`; поле `engine` из API не читается.

## Параметры [код]

Для ветки «Whisper ASR + NeMo диаризация» `engine/diarize_whisper.py:132-154`
принимает и получает из Rust (`neo.rs:1502-1522`) почти все общие флаги:
`--device`, `--compute-type`, `--language`, `--initial-prompt`, `--hotwords`,
`--hotword-limit`, `--hotword-weight`, `--repetition-penalty`,
`--no-speech-threshold`, `--log-prob-threshold`,
`--compression-ratio-threshold`, `--temperature`,
`--condition-on-previous-text`, `--suppress-silence-hallucinations`,
`--vad-enabled`, `--vad-min-silence-ms`, `--diar-exe`, `--diar-model`,
`--nemo-device`.

`--nemo-device` — это `active_device()`, не `neo_device` из настроек.

`num_speakers` не проброшен ни в CLI, ни в API. У Sortformer v2 он и не
поддерживается upstream [библиотека].

## Почему эти модели не основные

- Parakeet TDT v3 проигрывает GigaAM v3 на нашем корпусе: rough WER 0,2874
  против 0,2381 на `situation1.mp3` [замер, 2026-11-23, зафиксировано в памяти проекта].
- Nemotron Diarization дал 21 реплику вместо 17 эталонных на тестовом аудио
  [код-примечание: `modules.json:117`]; на трёх диалогах тоже хуже.
- Nemotron ASR — live-модель, для диалогов не рекомендована.

## Что НЕ трогать в текущей правке

GigaAM-доработки (VAD/longform, `num_speakers`, ONNX) не должны менять эту
ветку. Если позже захотим применить VAD-нарезку к NeMo, делать это через
переключатель режимов и отдельный замер, а не через общий хардкод.
