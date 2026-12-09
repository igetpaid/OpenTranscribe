# Silero VAD и longform-нарезка

Статус: используется внутри faster-whisper; для GigaAM — **[план]**.
Спецификация составлена 29.11.2026.

## Три варианта VAD, которые уже доступны или рассматриваются

| Вариант | Где | Размер | Параметры | Статус у нас |
|---|---|---|---|---|
| Silero внутри faster-whisper [библиотека] | `faster_whisper/vad.py`, вызов из `engine.py:286-291` | в составе пакета | `vad_filter`, `vad_parameters={"min_silence_duration_ms": ...}` | **работает**, есть UI `vad_enabled` / `vad_min_silence_ms` (`settings.rs:454-455`) |
| Silero VAD v6.2 GGUF [библиотека] | transcribe.cpp `docs/vad.md`, `VadSession` в `engine/transcribe_cpp/__init__.py:2118-2263` | `silero-vad-v6.2-F32.gguf` ~1,2 МБ, HF `handy-computer/silero-vad-v6.2-gguf` | `threshold`, `neg_threshold`, `min_speech_ms`, `min_silence_ms`, `speech_pad_ms`, `max_speech_ms` | Не вызывается ни в одном скрипте движка [поиск] |
| `istupakov/silero-vad-onnx` [библиотека] | onnx-asr, офлайн-кэш GigaAMGUI | small | через `onnx_asr` VAD API | Не установлен; кандидат вместе с ONNX-веткой GigaAM |

Лицензии HF-карт: силеро GGUF и ONNX — MIT; веса Sortformer — NVIDIA Open
Model License; PyAnnote segmentation 3.0 — MIT; WeSpeaker ResNet34 — Apache-2.0
[библиотека: HF API, проверено 29.11.2026].

## Как устроен longform у GigaAMGUI [библиотека: `src/core/asr/chunking.py`, `longform.py`]

1. Silero VAD выделяет участки с речью.
2. Перед отбрасыванием пауз проверяется `vad_regions_miss_active_audio`: если
   в «тихом» разрыве есть доля реального сигнала, файл покрывается целиком.
3. Речь режется на окна до 30 с с перекрытием 2 с; точка разреза ищется в
   минимуме энергии в радиусе ±2 с, минимальное окно — 5 с.
4. Каждое окно декодируется отдельно.
5. На стыке текст сшивается по словам: точное совпадение хвоста/начала, затем
   fuzzy через `SequenceMatcher`; дубли убираются; времена нормализуются к
   номинальному интервалу окна, таймлайн монотонный.

## Важное уточнение про GigaAM в transcribe.cpp [библиотека]

GigaAM v3 сам кодируется внутренними перекрывающимися окнами до 25 с, кадры
энкодера сшиваются в одну последовательность (`docs/models/gigaam.md:102-108`).
Поэтому разрыв с GigaAMGUI — **не «окна против целого файла»**, а VAD-управляемые
границы, отдельные `session.run` и word-level stitch.

## Можно ли применить к другим моделям? [план]

Да, но не хардкодом, а через переключатель и таблицу возможностей движка:

| Движок | Что уже есть | Нужен ли наш chunker |
|---|---|---|
| GigaAM / transcribe.cpp | внутренние окна 25 с, VAD не включён | да, приоритет [план] |
| Faster Whisper / CTranslate2 | Silero VAD, word timestamps, внутренняя сегментация | нет — дублирование |
| NeMo / nemo-speech.cpp | endpointing, `RecogniserConfig.vad` пока null; word offsets | только после замера, через нативный VAD-конфиг |
| Groq | один облачный POST, лимит 24 МБ | нет — отдельные запросы, другая стоимость |

Предлагаемые переменные: `chunking_mode = native | vad_windows | off`,
`chunk_max_s`, `chunk_overlap_s`, `vad_min_silence_ms`, `cut_energy_radius_s`.
По умолчанию `native` — текущее поведение любой модели не меняется.

## Что замерить до включения

WER/CER, RTF, число спикеров, пик VRAM/RAM и сравнение с текущим поведением
на трёх диалогах. Пока ни одного замера VAD-нарезки не сделано **[не проверено]**.
