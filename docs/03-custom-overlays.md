# 3. Надстройки, написанные именно в Open Transcribe

Это то, чего **нет** в Faster Whisper / NeMo / GigaAM / Groq «из коробки».
Здесь разобрано по исходникам, что именно делает каждая надстройка и где она
применяется.

## 3.1. Промпт-_sample_ вместо пустого промпта

**Файл:** `engine/engine.py::build_initial_prompt`, `engine/diarize_whisper.py::build_initial_prompt`.

```python
sample = initial_prompt if initial_prompt and initial_prompt.strip() else "Привет. Здравствуйте! Hello, how are you?"
words = [w.strip() for w in (hotwords or [])[:hotword_limit] if w.strip()]
glossary = ", ".join(w for w in words for _ in range(max(1, hotword_weight)))
return f"{sample} Слова: {glossary}"  # если слова есть
```

**Что делает на самом деле:**
- Если пользователь оставил `initial_prompt` пустым, подставляется фиксированная
  фраза «Привет. Здравствуйте! Hello, how are you?». Это не дефолт faster-whisper
  (там `initial_prompt=None`), а наша надстройка.
- Зачем: задаёт модели смешанный RU/EN контекст и «разговорный» стиль с самого
  первого сегмента. **[предположение]** особенно полезно, когда в записи
  встречаются английские слова — но прямых замеров нет.
- Побочный эффект: промпт **всегда** непустой, даже если пользователь «ничего не
  настраивал». Для режимов, где нужна максимально чистая модель, это нужно
  учитывать.

## 3.2. Глоссарий из hotwords с весами

**Файлы:** те же. Управляется настройками `hotwords`, `hotword_limit`, `hotword_weight`.

**Что делает:**
- Берём первые `hotword_limit` слов (по умолчанию 100).
- Повторяем каждое `hotword_weight` раз (по умолчанию 1).
- Склеиваем в строку «Слова: X, Y, Z» и добавляем к промпту-_sample_.

**Два разных механизма вWhisper:**
1. **Через `initial_prompt`** — то, что делает наш `build_initial_prompt`:
   слова идут в обычный текстовый промпт декодера.
2. **Через нативный `hotwords=` в `WhisperModel.transcribe`** — в `engine.py`
   в `_transcribe` есть и он (см. строку ~283 и передачу `hotwords` в вызов).
   **[код]** Там tokenizer`get_prompt` кодирует hotwords отдельно в `sot_prev`
   (только когда `condition_on_previous_text=False` и нет `prefix`).

То есть в `engine.py` hotwords могут попасть в модель **двумя путями одновременно** —
и через наш глоссарий в `initial_prompt`, и через нативный параметр. **[код]**
В `transcribe_file.py` и `diarize_whisper.py` используется только путь №1
(глоссарий через `build_initial_prompt`), нативный `hotwords=` туда не передаётся.

**Практический вывод:** hotwords в Open Transcribe — это реально рабочий механизм, но
«удвоенный» в основном движке. Если слово распознаётся плохо, имеет смысл попробовать
и `hotword_weight=2`, и отключение `condition_on_previous_text`. **[предположение]**

## 3.3. Подавление галлюцинаций на тишине

**Файлы:** `engine/engine.py`, `engine/diarize_whisper.py`, флаг
`--suppress-silence-hallucinations`. Настройка `suppress_silence_hallucinations=true`.

** что реально происходит** (по исходникам faster-whisper):

В `model.transcribe(...)` выставляются:
- `word_timestamps=True` — модель считает таймкоды для каждого слова (дороже);
- `hallucination_silence_threshold=2.0` — при обнаружении «аномального» сегмента
  (похожего на галлюцинацию) и длинной паузы вокруг него (>2 с) алгоритм
  пропускает эту паузу (сдвигает `seek`) и удаляет подозрительный сегмент.

В исходнике faster-whisper это выглядит примерно так (упрощённо):

```python
if options.hallucination_silence_threshold is not None:
    if first_segment is anomaly and gap_before > threshold and gap_after > threshold:
        seek = ...  # пропустить тишину
        current_segments[si:] = []
```

**Важно:** это **не** то же самое, что VAD.
- VAD (`vad_enabled`) вырезает тишину **до** подачи в модель.
- `suppress_silence_hallucinations` работает **после** генерации сегмента,
  используя word timestamps, и решает «похоже ли это на галлюцинацию в конце паузы».

**Ограничение:** faster-whisper помечает, что `hallucination_silence_threshold`
имеет смысл при `word_timestamps=True` и «большой упаковке»; мы это соблюдаем.
**[библиотека + код]**

## 3.4. Фразы-исключения

**Файл:** `state.rs::clean_exclusions` (строки ~1753–1771). Настройка `exclusions`
(список, редактируется в UI как многострочный текст, комментарии `#` игнорируются).

**Что делает:**
- Для каждой фразы ищет её в тексте без учёта регистра и удаляет **все** вхождения
  (пока `find` находит);
- Потом `split_whitespace().join(" ")` — схлопывает пробелы.

**Где применяется:** **[код]**
- диктовка (`start_recording`/`stop_recording` path),
- файлы (вкладка «Файлы»),
- **Live — нет**: в `live_thread` текст идёт через `append_live_sentence` и
  `plausible_live_text`, но `clean_exclusions` там не вызывается. To есть
  «фразы-исключения» — надстройка только для диктовки и файлов. **[не проверено на API]**
- перевод — clean_exclusions применяется к исходному тексту перед переводом.

**Ограничение:** если фраза-исключение «встроена» в слово (например, исключить
«ко» и получить «короткий» → «роткий»), алгоритм не различает границы слов.
Это простая строковая подстановка, а не NLP.

## 3.5. Live-эвристики

| Механизм | Файл | Что делает |
|---|---|---|
| `plausible_live_text` | `state.rs:825–836` | Отбрасывает кусок, если в нём <2 букв латиницы/кириллицы. Защита от каны/эмодзи, которые Whisper выдаёт на тишине. **[код]** |
| Непересекающиеся куски | `state.rs::live_transcribe_pending` (комментарий ~838–842) | Каждый кусок PCM снимается от последнего `consumed` до конца буфера — без перекрытия. Это исправляет старый баг «каждая фраза дублируется». **[код]** |
| `append_live_sentence` | `state.rs:744–771` | Уважает «Clear text» даже если клик был после захвата куска (`live_reset.swap`); добавляет `\n\n` при `paragraph=true` или один пробел иначе; эмитит событие `live-text` с полным текстом и дельтой. **[код]** |
| `live_pause_sec` | `local_api.rs`, `state.rs` | Пауза, после которой кусок считается законченным и уходит в распознавание. Не влияет на саму модель. |

**Важно про Live и настройки:** Live берёт `hotwords`, `initial_prompt` и весь
`recognition_json()` напрямую из состояния (`state.rs:788–806`, `1220–1244`).
То есть **все настройки распознавания работают в Live**, но через API их нельзя
переопределить — у `live_start` нет полей `temperature`/`vad_enabled` и т.п.
**[код + API-таблица]**

## 3.6. Groq-промпт

**Файлы:** `settings.rs::effective_groq_prompt`, `engine/transcribe_groq.py`.
Настройки: `groq_prompt_mode`, `groq_use_hotwords`, `groq_temperature`, `groq_language`,
`groq_api_key`, `api_use_groq_key` (гейк для API).

**[код]** Для онлайн-модели собирается отдельный системный промпт; hotwords
могут в него попадать, если `groq_use_hotwords=true`. Это **не** Whisper-промпт
и не параметры выше — Groq получает текст/аудио со своим API.

## 3.7. Итог: что реально «наше»

1. Промпт-_sample_ «Привет. Здравствуйте! Hello, how are you?» вместо пустого.
2. Глоссарий `Слова: ...` из hotwords с `hotword_limit`/`hotword_weight`.
3. `suppress_silence_hallucinations` как `word_timestamps + hallucination_silence_threshold=2.0`.
4. `exclusions` — постобработка строки (только диктовка/файлы).
5. Live-эвристики: `plausible_live_text`, непересекающиеся куски, уважение Clear.
6. Конкретные значения родных параметров, отличающиеся от дефолтов:
   `condition_on_previous_text=false`, `repetition_penalty=1.2`,
   `no_speech_threshold=0.72`, `vad_min_silence_ms=500`, `temperature="0.0"`.
7. Гейки приватности в API: `use_hotwords`, `use_initial_prompt`, `api_use_groq_key`.

Всё остальное (выбор beam_size=5, task, языки, архитектура VAD, дефолты движка
transcribe.cpp, дефолты Groq) — поведение самой модели/библиотеки, которое мы
не меняли.
