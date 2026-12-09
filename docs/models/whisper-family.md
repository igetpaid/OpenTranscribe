# Faster Whisper: large-v3-turbo и large-v3

Статус: работает, основная модель соло-ASR и диктовки. Спецификация
составлена 29.11.2026.

## Модели [код: `engine/modules.json:164-189`]

| id | Модель | Источник | Лицензия | Как скачивается |
|---|---|---|---|---|
| `whisper-turbo` | Faster Whisper large-v3-turbo | `deepdml/faster-whisper-large-v3-turbo-ct2` | MIT | Автоматически через кэш faster-whisper; в реестре `kind: info`, без URL/SHA |
| `whisper-v3` | Faster Whisper large-v3 | `Systran/faster-whisper-large-v3` | MIT | Так же |

Дефолты: `model` и `default_model` и `transcribe_model` = `large-v3-turbo`
(`settings.rs:473-474`).

## Рантайм [библиотека]

CTranslate2, переписанная реализация Whisper: до 4 раз быстрее оригинального
`openai/whisper` при той же точности, меньше памяти; 8-битное квантование и
на CPU, и на GPU. FFmpeg системно не нужен — аудио декодируется PyAV.

Compute types: `float32`, `float16`, `int8`, `int8_float16`, `bfloat16` и др.;
в Boltum поле `compute_type = "auto"` (`settings.rs:429`) [код].

GPU требует cuBLAS для CUDA 12 и cuDNN 9 [библиотека: README faster-whisper].
В реестре есть `cuda-addon` (`modules.json:190-203`) — cuBLAS + NVRTC,
подкачивается при первом запуске на NVIDIA GPU.

Ориентиры памяти upstream (не наша конфигурация): large-v2 на RTX 3070 Ti —
4525 МиБ fp16 и 2926 МиБ int8; small на CPU i7-12700K — 2257 МиБ fp32 и
1477 МиБ int8 [библиотека].

## Возможности, которые уже есть [код + библиотека]

- **Silero VAD** через `vad_filter=True` и `vad_parameters={"min_silence_duration_ms":
  ...}`; дефолт библиотеки — удалять только тишину длиннее 2 с
  (`engine.py:286-291`, `transcribe_file.py:285-289`, `diarize_whisper.py:167-177`).
- **Word timestamps**: включаются, когда `suppress_silence_hallucinations=true`
  (`engine.py:300-301`, `transcribe_file.py:298-299`); в `diarize_whisper.py:190`
  всегда `True`, потому что нужна привязка слов к репликам.
- **Галлюцинации в тишине**: `hallucination_silence_threshold=2.0`.
- **Temperature ladder**: `parse_temperature` (`engine.py:56-70`,
  `transcribe_file.py:147-158`).
- Перевод (`task="translate"`) работает для Whisper [библиотека].

## Что передаётся [код]

`Settings::recognition_json()` (`settings.rs:534-552`) целиком уходит в
`transcribe_file.py` (`state.rs:2146-2186,3099-3159`), в live- sidecar
(`state.rs:788-817,1220-1244,1259-1285`) и в «по голосам» с NeMo-диаризацией
(`neo.rs:1402-1433,1502-1522`).

Hotwords передаются, но **не как нативный аргумент**: `model.transcribe(...)`
не принимает `hotwords=`, слова подмешиваются в `initial_prompt` через
`build_initial_prompt()` (`engine.py:149-162,270-271,292`).

В live есть принудительные override: `condition_on_previous_text=false`,
`no_speech_threshold=0.8`, `compression_ratio_threshold=2.0`
(`state.rs:814-816`).

## Что не трогать

Custom-нарезка VAD/longform, которую планируем для GigaAM, **не нужна** этой
модели: у faster-whisper уже есть Silero VAD и внутренняя сегментация. Добавлять
второй слой нарезки — риск ухудшить таймкоды и дублировать текст.
