# 2. Локальный API и настройки распознавания

Разбор команд — `desktop/src-tauri/src/local_api.rs` (`handle_line`). Ответы —
`{"ok":true,...}` / `{"ok":false,"error":"..."}`.

## 2.0. Транспорты

| Транспорт | Точка входа | Примечание |
|---|---|---|
| Pipe | `\\.\pipe\LOCAL\OpenTranscribe-api` | Всегда; `LOCAL\` — только текущий сеанс Windows; 64 блокирующих инстанса, одна JSON-строка на запрос/ответ |
| HTTP | `POST http://127.0.0.1:<port>/mcp` | Стандартный MCP Streamable HTTP; **выключен по умолчанию**; `Host`/`Origin` проверяются |
| HTTP (простой) | `POST http://127.0.0.1:<port>/api` | Тот же JSON, что и в pipe; добавление для старых скриптов, не основной путь |
| OpenAI Audio | `POST http://127.0.0.1:<port>/v1/audio/transcriptions` | `multipart/form-data`; совместим с OpenAI SDK; вызов внутреннего `transcribe`, вторая модель не грузится |
| MCP | `OpenTranscribe-mcp.exe`, stdio JSON-RPC 2.0 | 16 инструментов = 16 команд; `tools/call` → pipe, вторая модель не грузится |
| CLI | `OpenTranscribe-cli.exe <cmd> [key=value ...]` | Тот же pipe; `status`, `options`, `transcribe <file>`, `diarize <file ...>` и др.; без GUI — явная ошибка |

Pipe и простой `/api` вызывают один и тот же `handle_line`. Стандартный `/mcp`
и stdio-MCP проходят через `mcp::dispatch`, который для `tools/call` всё равно
пересылает команду в pipe. Семантика команд и подстановка настроек ниже поэтому
одинаковы для всех транспортов. `[код]` `http_api.rs`, `mcp.rs`,
`local_api.rs::handle_line`.

**Pipe: почему `LOCAL\`.** Старое имя `\\.\pipe\OpenTranscribe-api` было глобальным для
машины. Префикс `LOCAL\` — рекомендованный Microsoft способ ограничить канал
текущим сеансом: клиенты из другого сеанса (RDP, другой пользователь) его не
видят. Дополнительно выставлен `PIPE_REJECT_REMOTE_CLIENTS`. Старый VK-бот не
используется, совместимость с ним сознательно не сохранялась. Ограничение:
сервер держит **64** блокирующих инстанса, поэтому больше 64 одновременных
клиентов ждут очереди; это нормально для коротких запросов, но не для
постоянного частого опроса. `[код]` `local_api.rs::{PIPE_NAME, INSTANCES, start}`.

**HTTP: стандарт и безопасность.** Слушатель поднимается только на
`127.0.0.1` и только при включённой галочке «Включить HTTP на 127.0.0.1» (по
умолчанию выключено). Host и Origin проверяются до маршрутизации; чужой Origin
даёт `403`. Стандартный путь — `POST /mcp`: один JSON-RPC на POST, ответ
`application/json`; SSE и сессии `Mcp-Session-Id` не нужны. Для современных
запросов обязательны заголовки `MCP-Protocol-Version`, `Mcp-Method` и
`Mcp-Name` для `tools/call`, совпадающие с телом; расхождение — `400` с
`-32020`. Неподдержанная версия — `400` с `-32022` и списком `data.supported`.
Legacy-`initialize` без заголовков разрешён как исключение. `[код]` `http_api.rs`.

**Пароль HTTP.** Поле «Пароль HTTP API» необязательно. Пустое значение —
пускаем любого локального клиента; заполненное — нужен
`Authorization: Bearer <пароль>` или `X-OpenTranscribe-Token: <пароль>`, иначе `401`.
Это удобный локальный замок, а не криптозащита: он не распространяется на pipe
и stdio-MCP. `[код]` `settings.rs::api_http_token`, `http_api.rs::check_token`.

**Готовый конфиг MCP-клиента** (Claude Desktop — `%APPDATA%\Claude\claude_desktop_config.json`, Cursor — `%USERPROFILE%\.cursor\mcp.json`):

```json
{
  "mcpServers": {
    "OpenTranscribe": {
      "command": "D:\\OpenCode Projects\\OpenTranscribe\\OpenTranscribe-mcp.exe",
      "args": []
    }
  }
}
```

`OpenTranscribe.exe` должен быть запущен. stdio-мост не грузит модель и не расходует
VRAM: он пересылает вызовы в тот же pipe. `[код]` `mcp.rs`, `bin/OpenTranscribe-mcp.rs`.

**CLI.** `OpenTranscribe-cli.exe status`, `OpenTranscribe-cli.exe options`,
`OpenTranscribe-cli.exe transcribe <file> format=srt language=ru`,
`OpenTranscribe-cli.exe diarize <file1> <file2> --json '{"num_speakers":2}'`.
Аргументы `key=value` превращаются в поля JSON (`true`/`false` — bool,
числа — для известных числовых полей), `--json` мержит готовый объект.
Ответ печатается как JSON; `ok:false` даёт exit 1, отсутствующий GUI — exit 2
с явным сообщением. `[код]` `bin/OpenTranscribe-cli.rs`.

`input`/`files` в `transcribe` и `diarize` принимают папки: они раскрываются в
аудио/видео файлы (`recursive: true` — включая вложенные). Явно указанные файлы
проверке расширения не подвергаются — старое поведение сохранено. `[код]`
`local_api.rs::input_files`.

**Короткий ответ:** настройки передаются внешним программам **не все**.
API — это не «зеркало UI» по конфигурации; это набор команд, у которых есть
свои явные поля запроса, а пропущенные поля подставляются из настроек приложения.
При этом часть настроек распознавания в запросе можно переопределить, а часть —
только изменить в UI/файле настроек перед вызовом.

## 2.1. Как устроена подстановка

Пример из `local_api.rs` (`live_start`, строки ~740–760):

```text
model       = req.model       если не пусто, иначе settings.model
mic         = req.mic         если не пусто, иначе settings.microphone
language    = req.language    если не пусто, иначе settings.language
engine      = req.engine      если не пусто, иначе settings.live_engine
pause_sec   = req.pause_sec   если указано, иначе settings.live_pause_sec
paragraph   = req.paragraph   если указано, иначе settings.live_paragraph
keep_dictation = ...          если указано, иначе settings.live_keep_dictation
```

То есть **внешняя программа видит и может переопределить только то, что описано в
полях запроса**. Остальное «происходит» внутри по текущим настройкам — но не
возвращается назад в ответе.

## 2.2. Матрица: команда → настройки

| Команда | Явные поля запроса (переопределяют настройки) | Что берётся из настроек, если не указано | Что НЕ передаётся внешней программе |
|---|---|---|---|
| `status` | — | — | всё; ответ только состояние |
| `options` / `models` | — | список моделей/языков | текущие значения настроек не раскрываются (кроме того, что явно легло в `options`) |
| `modules`, `module_verify` | — | каталог `engine/modules.json` | — |
| `module_download`, `module_remove` | `id` | URL/SHA из каталога | — |
| `transcribe` | `path`, `language`, `format`, `model`, `translate`, `translate_to`, `use_hotwords`, `use_initial_prompt`, `hotwords`, `initial_prompt`, `output_dir`, `output_name`, `keep_original`, `keep_temp_wav`, `device`, `compute_type`, `temperature`, `condition_on_previous_text`, `suppress_silence_hallucinations`, `repetition_penalty`, `no_speech_threshold`, `log_prob_threshold`, `compression_ratio_threshold`, `vad_enabled`, `vad_min_silence_ms`, `hotword_limit`, `hotword_weight` | всё вышеперечисленное, если поле пропущено, берётся из `Settings`/`recognition_json()` | `exclusions` (): применяются внутри, но не являются полем запроса; `groq_*` — отдельно, см. ниже |
| `diarize` | `path`, `model`, `format`, `output_dir`, `output_name`, `engine`, `speakers`, ... | модель/язык/движок из настроек | Whisper-настройки **не** уходят в GigaAM-ветку (там их нет в принципе) |
| `translate` | `text`, `to`, `from` | `translate_to` и пр. | Whisper-настройки не нужны |
| `live_start` | `model`, `mic`, `language`, `engine`, `pause_sec`, `paragraph`, `keep_dictation`, `neo_model` | те же из `Settings` | `hotwords`, `initial_prompt`, весь `recognition_json()` — живут внутри (`run_live_chunk` берет их напрямую из состояния) |
| `live_status` | — | — | текст/состояние; настройки не возвращаются |
| `live_stop`, `live_clear`, `live_save` | `path`/`format` у `live_save` | — | — |
| `cancel`, `cancel_diarize` | — | — | — |

> В таблице выше «не передаётся» означает: нет поля в JSON-запросе и нет поля в
> JSON-ответе. Настройка всё равно **используется** внутри приложения.

### 2.2.1. Форматы результата: `txt` / `md` / `srt` / `vtt`

`options.formats` возвращает `["txt", "md", "srt", "vtt"]`. В командах
`transcribe` и `diarize` поле `format` принимает все четыре значения.
`live_save` по-прежнему принимает только `txt`/`md`: у живого текста нет
пословных временных меток.

Таймкоды берутся **только из модели**: из `seg.start/end` и word timestamps
Faster Whisper, из `t0_ms/t1_ms` GigaAM, из word timestamps `nemo-speech`.
Если таймкодов нет, SRT/VTT не создаётся — а завершается явной ошибкой.
Поэтому `groq-*` модели при запросе `srt`/`vtt` возвращают ошибку, а не файл с
выдуманными интервалами.

В «По голосам» метка спикера пишется прямо в тексте cue (`Speaker 1: ...`);
числовые метки движка приводятся к тому же виду, что и в текстовом выводе, и
участвуют в переименовании спикеров. Перевод для SRT/VTT делается **по cue**,
чтобы переведённые слова остались на своих исходных таймкодах.

Финальное событие `done` дополнительно несёт `format` и `segments[]`
(`start`, `end`, `text`, опционально `speaker`). В JSON-ответе API поле `text`
остаётся чистым текстом без разметки субтитров, а `segments` содержит те же
реальные интервалы. Объединение нескольких файлов (`merge`) с `srt`/`vtt`
запрещено явной ошибкой: склеить plain text в `.srt` значит солгать о таймингах.
Событие `done` несёт и `words[]` (`word`, `start`, `end`) — только реальные
пословные метки Faster Whisper/GigaAM, если движок их вернул.

### 2.2.2. OpenAI-совместимый endpoint

`POST /v1/audio/transcriptions` принимает `multipart/form-data` с полями
`file`, `model`, `language`, `prompt`, `response_format`, `temperature` и
`timestamp_granularities[]`. Загруженный байт-поток пишется в отдельную
временную папку; внутри имя файла фиксированное, а расширение берётся из
исходника (список расширений ограничен). После ответа папка удаляется. Имя
файла клиента никогда не используется как путь.

* `response_format`: `json` (по умолчанию), `text`, `srt`, `vtt`,
  `verbose_json`, `diarized_json`.
* `verbose_json` содержит `text`, `language`, `duration`, `segments[]`
  (реальные `start`/`end`) и `words[]` **только** при
  `timestamp_granularities[]=word`. Без этого параметра ключа `words` нет.
* `model: whisper-1` — псевдоним активной модели (`api_model`, иначе
  `transcribe_model`). Неизвестное имя — `400`.
* `prompt` принимается только при включённом `api_use_initial_prompt`;
  иначе `400` (личные слова не утекают через API).
* Явный `400`: `stream`, `include=logprobs`, неизвестный параметр,
  `/v1/audio/translations`, а также `srt`/`vtt`/`diarized_json`/word timestamps
  для `groq-*` (у Groq нет реальных таймкодов). Неподдерживаемое никогда не
  игнорируется молча.

### 2.2.3. `diarized_json`

Формат сделан по образцу OpenAI `gpt-4o-transcribe-diarize` и GigaAMGUI:
**segment-first, без ключа `words`**. Ответ:

```json
{
  "task": "transcribe",
  "duration": 3.25,
  "text": "Привет,\nкак дела?",
  "segments": [
    {"id": "seg_001", "type": "transcript.text.segment",
     "start": 0.0, "end": 1.5, "speaker": "A", "text": "Привет,"},
    {"id": "seg_002", "type": "transcript.text.segment",
     "start": 1.5, "end": 3.25, "speaker": "B", "text": "как дела?"}
  ]
}
```

* Сегменты приходят из внутреннего ответа `diarize` (реальные метки
  `diarize_whisper.py` / `diarize_gigaam.py` / nemo-speech), **не** из
  распарсенного обратно SRT. Таймкоды не выдумываются.
* Метки спикеров — `A`, `B`, … в порядке первого появления, не числовые id
  движка. В UI/SRT/VTT остаётся `Speaker N` — это разные слои.
* `text` — обычный текст реплик через `\n`, без SRT/VTT-разметки и без
  префиксов спикера. `duration` = максимальный реальный `end`.
* Диаризация использует настройки вкладки «По голосам» (ASR-модель и
  диаризатор), а не модель одиночной транскрипции.
* `prompt` и `timestamp_granularities[]=word` с `diarized_json` → явная `400`:
  слова остаются в `verbose_json`. Если диаризация не вернула сегменты с
  меткой спикера — тоже `400`, а не выдуманный `A` для всех.

HTTP включается и пароль задаются теми же настройками, что и для `/api`/`/mcp`;
пустой `api_http_token` = любой локальный клиент. `[код]` `http_api.rs`.

## 2.3. `transcribe`: как именно работают переопределения

Ключевая структура — `ApiTranscribeOpts` (`state.rs:2845+`). Логика в
`transcribe_api_files` (`state.rs:2960+`):

1. Сначала читаются настройки приложения (Lock на `state.settings`).
2. Для каждого поля:
   - если в запросе передано **непустое/явное** значение — оно побеждает;
   - иначе берётся значение из настроек;
3. Для булевых флагов домена `Option<bool>` (`condition_on_previous_text`,
   `suppress_silence_hallucinations`) различаются `не указано` (None) и
   `указано false` (Some(false)) — это важно, иначе нельзя было бы включить
   то, что в настройках выключено, и наоборот.
4. Для hotwords/initial_prompt есть **дополнительный гейк**:
   - `use_hotwords: false` (или пустой массив) → hotwords не используются,
     **даже если они есть в настройках**;
   - `use_initial_prompt: false` → initial_prompt не используется;
   - это сделано специально, чтобы внешняя программа случайно не унаследовала
     личные словари пользователя. Явно переданные `hotwords`/`initial_prompt`
     работают независимо от гейка.

После этого все значения уходят в тот же `transcribe_file.py`, что и UI-вкладка
(`, build_local` в `state.rs:3227+`), то есть **API и UI используют один и тот же
код распознавания**. Разница только в источнике параметров.

## 2.4. Groq и приватные ключи

- В запросе можно передать `api_use_groq_key: true` — тогда приложение всё-таки
  использует `groq_api_key` из настроек. **[код]** `state.rs:2973–2982`.
- Без этого флага ключ из настроек **не** подставляется; можно передать свой
  ключ явно в поле `groq_api_key` запроса.
- Нет тихого локального фолбэка при ошибке Groq в API — ошибка остаётся ошибкой.
  (В UI-вкладке файлов фолбэк на локальную модель есть — это старое поведение,
  сохранённое аддитивно.)

### 2.4.1. Источник URL (только GUI)

Вкладки «Распознать из файла» и «По голосам» имеют кнопку «Вставить URL»:
открывается окно со списком ссылок (одна на строку) и тремя кнопками —
«Закрыть», «Скачать» и «Скачать и расшифровать». Скачивание происходит прямо в
диалоге: в очередь попадают уже локальные файлы, отдельной сущности URL в очереди
нет. Вторая кнопка запускает обработку только успешно скачанных файлов; ошибки
остаются отдельными строками очереди. Окно можно закрыть во время загрузки —
скачивание продолжится в фоне. Прямые `http`/`https`-ссылки с известным
медиа-расширением скачиваются потоково через `ureq`, остальные — через
`yt-dlp.exe` 2026.11.23 (SHA-256 проверяется при первой загрузке в `engine\`).
Ошибка прямого скачивания **не** переключает на yt-dlp; неподдерживаемая схема,
логин/пароль в ссылке, сетевая ошибка и превышение лимита дают явную ошибку в
строке очереди. Именем файла служит заголовок ролика из yt-dlp (для прямых ссылок
— имя файла из URL); если заголовка нет, используется `Watch`, а дубли нумеруются
обычным механизмом очереди. `[код]` `url_media.rs`,
`commands.rs::download_url_media`, `UrlImportDialog.tsx`.

Аналогично GigaAMGUI (`src/gui/download_mixin.py`): скачанный файл становится
обычным элементом очереди, а URL как отдельная сущность живёт только в
API-запросе (`src/services/mcp_backend.py`).

Лимит на один файл — настройка «Данные и обновления → Лимит загрузки по URL,
ГБ» (`url_download_limit_gb`, по умолчанию `2.0`; `0` = без лимита). `[код]`
`settings.rs`, `SettingsView.tsx`. Через локальный API URL **не** принимается:
команды `transcribe`/`diarize` по-прежнему ждут локальные пути.

## 2.5. Что это значит на практике

**Да, настройки «доезжают» до внешних программ — но не как конфигурация, а как
дефолты для полей запроса.**

- Если внешняя программа шлёт `{"cmd":"transcribe","path":"..."}` — она получит
  распознавание **со всеми текущими настройками** (язык, модель, VAD, пороги,
  suppress, hotwords — в зависимости от гейков).
- Если она шлёт `{"cmd":"transcribe","path":"...","temperature":"0.0,0.2","vad_enabled":false}` — эти два поля перекроют настройки, остальное останется из настроек.
- Если она хочет **не** использовать ваши hotwords/промпт — ставит `use_hotwords:false`,
  `use_initial_prompt:false`.
- Но она **не может** запросить «какие у меня hotwords» или «какой у меня
  `repetition_penalty`» через API — таких полей нет. И не может изменить
  `exclusions` через API. Для этого нужно править UI/настройки.

Практический вывод: **API полный по функциональности (все операции UI доступны),
но не полный по прозрачности конфигурации** (настройки не перечисляются и не
возвращаются). Если задать вопрос «передаются ли наши настройки другим
программам?» — честный ответ: *передаются как неявные дефолты, а не как явные
данные; переопределяются явными полями; приватные_hotwords защищены гейками.*
