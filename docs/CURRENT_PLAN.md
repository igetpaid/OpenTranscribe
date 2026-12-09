# Текущий план действий — зафиксировано 30.11.2026

Это рабочий план, не история. Если контекст сжался — начать отсюда.
Исторические/исследовательские документы переехали в `docs/archive/`.
Актуальный ориентир продукта — [VISION.md](VISION.md) (бывший `30.11 prompt.txt`).
Статус реализации и следующие шаги — в этом файле.
Передача контекста в новую папку Open Transcribe —
[HANDOFF-OPEN-TRANSCRIBE.md](HANDOFF-OPEN-TRANSCRIBE.md).

## Решения владельца

1. CLI — **только мост к запущенному Open Transcribe** через pipe (`\\.\pipe\LOCAL\OpenTranscribe-api`),
   без второй загрузки модели. Если приложение не запущено — явная ошибка.
2. SRT/VTT — **везде**: «Распознать из файла» и «По голосам», как у GigaAMGUI.
3. `diarized_json` — отдельной 4-й волной после трёх основных пунктов.
4. Groq не даёт таймкодов: для `srt`/`vtt`/`verbose_json` — явная ошибка, не выдумывать.
5. Не поддерживаемые параметры OpenAI (`stream`, `include=logprobs`,
   `/v1/audio/translations`) — явный 400, не тихое игнорирование.
6. После каждой волны: `cargo test`, smoke живого API, `build.bat`.
   Старые результаты 29.11 и temp-эксперименты не трогать.
7. Модели — заранее отобранный набор Open Transcribe, пользователь свои не добавляет.
   Приложение само докачивает модели и зависимости из известных источников,
   при блокировке — из запасного. Вес дистрибутива и число зависимостей
   минимизируем. Токены — только понятная инструкция и, если понадобится,
   отдельное меню, а не общий конструктор моделей.

---

## Следующий шаг — упрощение загрузки моделей [PLAN]

Не начинать код без отдельного запроса. Сначала разобраться и зафиксировать:

1. Откуда сейчас берутся модели и зависимости (репозитории, URL, SHA-256,
   размеры), что реально попадает в дистрибутив и почему он такой тяжёлый.
2. Какие модели нам действительно нужны в заранее отобранном наборе и какую
   задачу закрывает каждая (GigaAM — подробная разметка/диаризация,
   Faster Whisper — чистка эканья/мэканья и дефектов речи и т.д.).
3. Как определять характеристики компьютера и автоматически выбирать под них
   модель из нашего набора, без ручного добавления пользователем.
4. Как делать запасные источники, если репозиторий заблокирован, и где хранить
   их список.
5. Где показывать токены: Groq — инструкция; HuggingFace сейчас не нужен,
   но если появится — отдельное меню, а не общий конструктор моделей.
6. Всё проверяем в `.opencode/temp/`, прод меняем только после доказанного
   выигрыша. Старые `boltun` и результаты 29.11 не трогать.

## Волна 1 — SRT/VTT везде [ГОТОВО]

**Цель:** форматы `srt`/`vtt` доступны в UI и API и для соло, и для «По голосам»;
`verbose_json` получает реальные сегменты.

- [x] `engine/subtitles.py` — единый форматтер: `format_srt(segments)`,
      `format_vtt(segments)`, проверка/нормализация таймкодов, `HH:MM:SS,mmm` /
      `HH:MM:SS.mmm`, отказ от пустых/отрицательных/перевёрнутых интервалов.
- [x] `engine/transcribe_file.py` — собрать `segments` из `seg.start/end` +
      `seg.words`; `--format srt|vtt`; `done` включает `segments`.
- [x] `engine/transcribe_gigaam.py` — собрать `segments` из `result.tokens`
      (`t0_ms/t1_ms/text`); `--format srt|vtt`; `done` включает `segments`.
- [x] `engine/transcribe_groq.py` — явная ошибка на `srt`/`vtt`.
- [x] `engine/diarize_whisper.py` — сегменты со спикером через
      `speaker_for(start,end,turns)`; SRT/VTT с меткой спикера в cue.
- [x] `engine/diarize_gigaam.py` — сегменты со спикером через
      `speaker_for(t_ms,turns,prev)`; SRT/VTT с меткой спикера.
- [x] Rust: приём `srt`/`vtt` вместо принудительного `txt`:
      `local_api.rs`, `options.formats`, `neo.rs` (3 пути, включая nemo-speech
      `--format json --word-times`), `state.rs::api_script_response`,
      `subtitles.rs` (новый общий модуль), `commands.rs`.
- [x] UI: `i18n.ts`, `outputNames.ts`, списки форматов в `TranscribeView.tsx` /
      `DiarizeView.tsx`; `live_save` оставлен только `txt/md`.
- [x] Тесты форматтера (SRT/VTT, спикеры, граничные таймкоды) + smoke на реальном
      15-секундном фрагменте: solo Whisper SRT, solo GigaAM VTT, diarize Whisper,
      diarize GigaAM, явная ошибка Groq. `cargo test` 27/27, `npm run build` OK.

**Проверка (факт):** `cargo test` 28/28, `npm run build` OK, `build.bat` BUILD OK.
Через pipe живого приложения: `options.formats` = `txt,md,srt,vtt`; `transcribe`
с `format=srt` вернул 2 сегмента; `diarize` с `format=vtt` записал 5 cue с
`Speaker 1/2`. Таймкоды из модели, выдуманных интервалов нет.

## Волна 2 — OpenAI-совместимый endpoint [ГОТОВО]

`POST http://127.0.0.1:<port>/v1/audio/transcriptions`

- [x] `http_api.rs`: байтовое чтение body с лимитом (64 МБ для аудио),
      multipart/boundary, безопасное имя temp-файла, allowlist расширений,
      cleanup. Accepted-сокет принудительно переводится в blocking: иначе на
      Windows multipart-тело, пришедшее несколькими пакетами, рвало соединение.
- [x] Поддерживаемые `response_format`: `json`, `text`, `srt`, `vtt`, `verbose_json`.
- [x] `verbose_json`: `text`, `language`, `duration`, `segments[{id,start,end,text}]`,
      `words[{word,start,end}]` только при `timestamp_granularities[]=word`.
- [x] `model`: `whisper-1` = псевдоним активной модели; неизвестный → 400.
- [x] `prompt` только при `api_use_initial_prompt`, иначе 400 (приватность).
- [x] Auth: пустой `api_http_token` = любой локальный клиент; задан → Bearer
      или `X-OpenTranscribe-Token`, иначе 401.
- [x] Явный 400: `stream`, `include=logprobs`, неизвестный параметр,
      `/v1/audio/translations`, `groq-*` + srt/vtt/diarized_json/verbose_json/word.
      `diarized_json` реализован в волне 4.
- [x] Smoke: 17/17 проверок stdlib-multipart 5 раз подряд, 2/2 через официальный
      OpenAI Python SDK (`base_url=.../v1`, временный venv в `.opencode/temp`).
      `cargo test` 30/30, `npm run build` OK, `build.bat` BUILD OK.
      `data/settings.json` после smoke восстановлен из бэкапа побайтово; HTTP
      снова выключен, pipe жив (`options.formats` = `txt,md,srt,vtt`).
      Также `--ci` в `build.bat` больше не запускает GUI — оболочка не висит.

## Волна 3 — CLI [ГОТОВО]

- [x] `desktop/src-tauri/src/bin/OpenTranscribe-cli.rs` — ручной парсинг без `clap`,
      вызов `local_api::call` через pipe; `--json` для сложных объектов,
      `key=value`, позиционный файл для `transcribe`/`diarize`.
- [x] Команды: `status`, `options`, `modules`, `transcribe`, `diarize`,
      `translate`, `live_*`, `cancel*`, `module_*`; `ok:false` → exit 1,
      GUI не запущен → exit 2 с «Запустите OpenTranscribe.exe».
- [x] `build.bat`: копирует `OpenTranscribe-cli.exe` в корень.
- [x] Smoke: `cargo test` 36/36 (33 lib + 3 CLI), `build.bat` BUILD OK,
      4/4 проверок живого CLI (`status`, `options`, `transcribe` с SRT,
      неизвестная команда) + отдельная проверка «приложение не запущено».

## Волна 4 — `diarized_json` [ГОТОВО]

Выбран **вариант A**: OpenAI-совместимый segment-first формат **без `words`**.
Слова остаются только в `verbose_json` при `timestamp_granularities[]=word`.

- [x] Внутренний ответ `diarize` несёт реальные `segments[]` из
      `diarize_whisper.py` / `diarize_gigaam.py` / nemo-speech, а не распарсенный
      обратно SRT.
- [x] `POST /v1/audio/transcriptions` с `response_format=diarized_json` возвращает
      `task`, `duration`, `text`, `segments[{id,type,start,end,speaker,text}]`.
      `id` — строка `seg_001`, метки — `A`, `B`, … по первому появлению.
- [x] Ключа `words` в `diarized_json` нет. `timestamp_granularities[]=word` и
      `prompt` с этим форматом дают явную `400`. Groq — явная `400` (нет
      реальных таймкодов); `stream` и `include=logprobs` тоже `400`.
- [x] Диаризация использует настройки вкладки «По голосам», а не одинокую
      модель из `transcribe`: так не расходятся два селектора.
- [x] Smoke + documenting в `docs/02-api-and-settings.md`.

---

## Следующие шаги из Vision — обновлено 01.12.2026

Приоритеты перенесены сюда из бывшего `docs/30.11 prompt.txt` (строки 43–49):
это план, а не видение. Само видение осталось в [VISION.md](VISION.md).

1. **HTTP + MCP поверх уже существующего слоя команд** — ГОТОВО. Команды
   изолированы в `local_api.rs`; поверх них работают HTTP/MCP, а также
   OpenAI-совместимый endpoint и CLI (волны 2–3).
2. **Принимать папки в API** — ГОТОВО: `transcribe` и `diarize` раскрывают
   папку в `input` или `files`; `recursive: true` добавляет вложенные.
   Явно указанные файлы принимаются как раньше.
3. **URL-источник аудио в GUI** — ГОТОВО (01.12.2026, переработано в тот же
   день). Кнопка «Вставить URL» есть в обеих вкладках; одна ссылка на строку,
   несколько можно вставить сразу. В диалоге три кнопки: «Закрыть», «Скачать»
   и «Скачать и расшифровать». Скачивание происходит в диалоге: ссылки попадают
   в очередь уже локальными файлами, отдельной сущности `sourceUrl` больше нет.
   «Скачать и расшифровать» запускает только успешно скачанные; ошибки остаются
   строками очереди. Прямые http/https-ссылки на аудио/видео скачиваются
   потоково через `ureq`, остальные — через yt-dlp 2026.11.23 (`yt-dlp.exe`,
   SHA-256 зашит и проверяется при первой загрузке). Имя — заголовок ролика из
   yt-dlp, для прямых ссылок — имя файла из URL, fallback `Watch` с обычной
   нумерацией дублей. Лимит — в Настройки → «Данные и обновления», по умолчанию
   2 ГБ, `0` = без лимита. Неподдерживаемая схема, ошибка загрузки или
   превышение лимита дают явную ошибку в строке очереди, без тихого фолбэка.
   Через локальный API URL пока не принимается — API по-прежнему ждёт локальные
   пути. Подход сверен с GigaAMGUI: там URL тоже становится обычным файлом
   очереди (`download_mixin.py`), а `source kind` живёт только в API-запросе.
4. **Пользовательский каталог моделей** — НЕ ПЛАНИРУЕТСЯ. Это не наша модель
   продукта: пользователь не добавляет свои модели и не правит репозитории.
   `engine\modules.json` остаётся нашим заранее отобранным набором; задача —
   автоматически докачивать именно из него, а не пускать пользователя в
   конструктор.
5. **Экспорт эффективной конфигурации через `options`** — ЧАСТИЧНО. `options`
   уже возвращает `defaults` со всеми текущими настройками; отдельно проверить,
   что это именно эффективная конфигурация с учётом приватных гейков
   (`api_use_hotwords`, `api_use_initial_prompt`, `api_use_groq_key`).

Прочее из Vision, что осталось открытым: параллельная работа двух моделей
(сейчас движок обрабатывает распознавание последовательно). Пользовательские
fine-tune модели из Vision убраны — это чуждая нам модель продукта.

### При добавлении другого бэкенда диаризации

- Текущая прод-пара **GigaAM v3 Q8 GGUF + Sortformer v2.1 не принимает
  `num_speakers`**: Sortformer сам предсказывает ID, архитектурный предел —
  4 спикера. Поля нет ни в `local_api.rs:745-842`, ни в аргументах
  `diarize_gigaam.py:140-166`. Пример `num_speakers:2` в
  `docs/02-api-and-settings.md:66` и в help CLI — нерабочий: поле тихо
  игнорируется.
- План из `docs/GIGAAM_DIARIZATION_PLAN.md` §1.4 и §5 (шаг 2) остался
  **невыполненным**: `diarize_num_speakers = auto | 1..8`, по умолчанию `auto`.
- **Когда понадобится:** если добавляем бэкенд, который умеет задавать число
  спикеров (например ONNX/PyAnnote-ветка, как у GigaAMGUI). Тогда поле нужно
  пробрасывать в API, настройки и скрипт бэкенда.
- Для Sortformer допустимы только **пост-слияние кластеров до N** либо явный
  ответ «не поддерживается», как у GigaAMGUI. Пост-слияние пробовали в temp
  (`merge_speakers()`): число спикеров стало `2/2/2`, но текст на `phone_call`
  ухудшился — в прод не переносили. См. `docs/archive/DIALOGUE_QUALITY_29.11.md`.
- Переименование спикеров (`diarize_speaker_names`) — отдельная функция, её не
  смешивать с числом спикеров.

Старая итоговая оценка («не соответствует пока по открытости и транспортам»)
устарела: транспорты закрыты, открытость каталога моделей и URL-источника — нет.

---

## Важные файлы

- `desktop/src-tauri/src/local_api.rs` — слой команд (pipe/`/api`/`mcp`/CLI/HTTP).
- `desktop/src-tauri/src/http_api.rs` — loopback HTTP, multipart и роуты.
- `desktop/src-tauri/src/neo.rs` — запись результатов «По голосам».
- `desktop/src-tauri/src/state.rs` — вызов скриптов, `api_script_response`.
- `engine/transcribe_file.py`, `transcribe_gigaam.py`, `transcribe_groq.py`,
  `diarize_whisper.py`, `diarize_gigaam.py` — источники таймкодов.
- `build.bat` — обязателен после правок исходников/UI.
- `data/settings.json` — не трогать руками без нужды (приложение само пишет `last_view`).
- `docs/archive/DIALOGUE_QUALITY_29.11.md` — архивный разбор temp-вариантов
  29.11 (20 с окна, word merge, VAD, ONNX): почему средний WER лучше, а
  `phone_call` хуже, и почему в прод пока не переносим.
