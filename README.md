# Open Transcribe — локальная расшифровка речи и API для других программ

**Open Transcribe** — портативное Windows-приложение для распознавания речи: микрофон,
аудио- и видеофайлы, разделение голосов по спикерам. Работает локально, модель
держит в памяти (GPU или CPU), а уже загруженную модель могут переиспользовать
другие программы через локальный API.

## Что умеет

| Возможность | Где в интерфейсе | Что используется |
|---|---|---|
| Распознать файл | вкладка «Распознать из файла» | Faster Whisper (локально) или Groq (онлайн) |
| По голосам | вкладка «По голосам» | **GigaAM-v3 Q8 + Sortformer v2.1** по умолчанию; Parakeet, Whisper и старые модели диаризации доступны как альтернативы |
| Live | вкладка «Live» | Whisper или Nemotron 3.5 ASR Streaming; микрофон, системный звук или оба источника |
| Файлы по ссылке | кнопка «Вставить URL» в «Распознать из файла» и «По голосам» | Прямые http/https-ссылки или yt-dlp; скачивание кнопками «Скачать» / «Скачать и расшифровать» |
| Скачанные модели | Настройки → «Скачанные модели и файлы» | Каталог `engine\modules.json`, загрузка с проверкой SHA-256 |
| Локальный API | Настройки → API | Pipe, loopback HTTP и MCP-stdio: файлы, «По голосам», Live, модули, настройки |

Модели и DLL **не поставляются внутри `OpenTranscribe.exe`**: пользователь скачивает
только нужные модули. Отсутствие модуля, сетевая ошибка или несовпадение
SHA-256 всегда даёт явную ошибку — тихой подмены другой моделью нет.

> Ориентир продукта и список функций — [docs/VISION.md](docs/VISION.md).
> Текущий статус и следующие шаги — [docs/CURRENT_PLAN.md](docs/CURRENT_PLAN.md).
> Передача контекста в новую папку Open Transcribe —
> [docs/HANDOFF-OPEN-TRANSCRIBE.md](docs/HANDOFF-OPEN-TRANSCRIBE.md).

> Как собрать приложение — см. [BUILD.md](BUILD.md).

---

## Быстрый старт

1. Запустить `OpenTranscribe.exe`.
2. Открыть **Настройки → Скачанные модели и файлы** и скачать нужные модули.
   Для «По голосам» по умолчанию нужны три записи группы GigaAM: модель,
   Sortformer v2.1 и CPU+Vulkan-рантайм transcribe.cpp (~18 МБ).
3. В **Настройки → API** включить «Принимать запросы от других программ»
   (по умолчанию включено).
4. Отправить запрос на канал `\\.\pipe\LOCAL\OpenTranscribe-api`, например:

   ```json
   {"cmd":"transcribe","input":"C:\\audio\\voice.ogg","language":"ru"}
   ```

Модули можно скачать и автоматически: при запуске «По голосам» с GigaAM
приложение само докачает недостающие файлы с прогрессом и проверит контрольные
суммы. Кнопки «Проверить» и «Удалить» есть в том же разделе настроек; удаление
спрашивает подтверждение.

---

## Файлы по ссылке

Кнопка **«Вставить URL»** есть под зоной перетаскивания в обеих вкладках —
«Распознать из файла» и «По голосам». Открывается окно, куда можно вставить
одну ссылку или сразу несколько, по одной на строку. В окне три кнопки:
**«Закрыть»**, **«Скачать»** и **«Скачать и расшифровать»** (крайняя справа).
Ссылки превращаются в локальные файлы до попадания в очередь: «Скачать»
добавляет файлы в очередь, вторая кнопка сразу запускает обработку успешно
скачанных. Ошибки остаются в очереди отдельными строками — расшифровка
остальных файлов из-за них не блокируется. Во время загрузки окно можно
закрыть: скачивание продолжится в фоне, а готовые файлы появятся в очереди.

- Прямые `http`/`https`-ссылки на аудио или видео (с известным расширением)
  скачиваются потоково. Ошибка такой загрузки не переключает на другой бэкенд.
  Ссылки без известного расширения и страницы сайтов идут через `yt-dlp`.
- Именем файла в очереди становится заголовок ролика, полученный через
  `yt-dlp`; для прямых ссылок — имя файла из URL. Если заголовка нет,
  используется `Watch`; повторы нумеруются обычным механизмом очереди.
- `yt-dlp.exe` версии **2026.11.23** скачивается при первом использовании в
  `engine\yt-dlp.exe`; SHA-256 проверяется (`622ed480…6d17e5c`). Для склейки
  форматов используется уже имеющийся `ffmpeg.exe`.
- Лимит на один файл задаётся в **Настройки → «Данные и обновления»**: по
  умолчанию 2 ГБ, значение `0` означает без лимита.
- Неверная схема, логин/пароль в ссылке, сетевая ошибка, отказ сайта или
  превышение лимита показываются явной ошибкой в строке очереди.

Локальный API пока принимает только локальные пути; вставка URL — функция GUI.

---

## Модели и загружаемые модули

Каталог — `engine\modules.json` в папке `engine` рядом с `OpenTranscribe.exe`. В нём для
каждого модуля записаны ID, группа, назначение, путь, URL, SHA-256, размер,
лицензия и запасные ссылки. Модули GigaAM кладутся в `engine\modules\`, а старые
модули NeMo — по своим путям в `engine\neo\`. Все загруженные файлы **не попадают
в Git**.

| Модуль | ID | Размер | Назначение |
|---|---|---:|---|
| GigaAM-v3 e2e-rnnt Q8_0 | `gigaam-v3` | 274 МБ | Основной ASR для «По голосам», подробная русская расшифровка |
| Sortformer 4spk v2.1 Q8_0 | `sortformer-v21` | 139 МБ | Диаризация для GigaAM; старые модели с transcribe.cpp несовместимы |
| transcribe.cpp 0.4.2 CPU+Vulkan | `transcribe-runtime` | 18 МБ архив | Рантайм для GigaAM и Sortformer v2.1; CUDA-версия (~203 МБ) не нужна |
| Parakeet TDT 0.6B v3 Q8_0 | `parakeet-v3` | 714 МБ | Предыдущая ASR-модель «По голосам», альтернатива через nemo-speech.exe |
| Sortformer 4spk v2 Q8_0 | `sortformer-v2` | 147 МБ | Диаризация для Parakeet/Whisper |
| Nemotron 3.5 ASR / 3 Diarization | `nemotron-asr`, `nemotron-diar` | 742 / 107 МБ | Live и альтернативная диаризация через nemo-speech.exe |

Faster Whisper (`large-v3-turbo`, `large-v3` и др.) скачивается стандартным
кэжем Hugging Face при первом использовании. Онлайн-модели Groq требуют
свой ключ: его можно передать в запросе (`api_key`) или разрешить API
пользоваться ключом из настроек (`api_use_groq_key`, по умолчанию выключено).

---

## Локальный API

### Подключение

Один и тот же набор команд доступен через три транспорта:

| Транспорт | Адрес | Когда использовать |
|---|---|---|
| Pipe | `\\.\pipe\LOCAL\OpenTranscribe-api` | Всегда включён, без порта и токена; только текущий сеанс Windows |
| HTTP | `http://127.0.0.1:8765/mcp` | Стандартный MCP Streamable HTTP; **по умолчанию выключен**, включается в Настройки → API |
| HTTP (простой) | `http://127.0.0.1:8765/api` | Тот же JSON, что и в pipe; оставлен для старых скриптов |
| MCP | `OpenTranscribe-mcp.exe` (stdio) | Claude Desktop, Cursor и другие MCP-клиенты |

**Pipe.** Протокол — одна JSON-строка запроса и одна JSON-строка ответа,
UTF-8, конец строки `\n`. Префикс `LOCAL\` ограничивает канал текущим сеансом
Windows: другой пользователь или процесс из другого сеанса (например, RDP)
его не увидит. Дополнительно стоит флаг `PIPE_REJECT_REMOTE_CLIENTS`.
Одновременно обслуживаются до **64** подключений; остальные клиенты ждут
очереди.
Токен pipe не нужен.

**HTTP.** По умолчанию выключен. После включения стандартный путь —
`POST /mcp`: один JSON-RPC на запрос, `Content-Type: application/json`,
ответ `application/json`. Обязательные заголовки современного MCP:
`MCP-Protocol-Version`, `Mcp-Method`, для `tools/call` ещё `Mcp-Name`;
в теле они дублируются в `params._meta`. `GET /health` возвращает
`{"ok":true,"service":"OpenTranscribe","transports":["pipe","http","mcp"],...}`.
Слушается только `127.0.0.1`; запросы с чужим `Host`/`Origin` отклоняются
(защита от DNS-rebinding). Изменение галочки/порта применяется без перезапуска.

Если в Настройки → API заполнить «Пароль HTTP API», каждый HTTP-запрос должен
нести `Authorization: Bearer <пароль>` (или `X-OpenTranscribe-Token: <пароль>`);
иначе — `401`. Это обычный локальный пароль, а не криптография: pipe и MCP
через stdio его не используют.

```powershell
Invoke-RestMethod -Uri 'http://127.0.0.1:8765/api' -Method Post `
  -ContentType 'application/json' -Body '{"cmd":"status"}'
```

**MCP.** `OpenTranscribe-mcp.exe` — отдельный процесс, который общается по stdio
(JSON-RPC 2.0, одна строка на сообщение) и пересылает вызовы в pipe уже
запущенного Open Transcribe. Вторая модель не загружается, VRAM не расходуется.
Поддерживаются `initialize` и `server/discover`, результаты несут
`resultType: "complete"`, версия проверяется на каждый запрос. Инструменты
MCP — те же 16 команд, что в таблице ниже (`tools/call` с `arguments` = поля
запроса), плюс структурированный результат в `structuredContent`.

Условия для всех транспортов: `OpenTranscribe.exe` запущен и в настройках включён API
(для HTTP отдельно — «Включить HTTP на 127.0.0.1»). Если API выключен,
ответ будет `{"ok":false,"error":"локальный API выключен в настройках"}`.

**Готовый конфиг для MCP-клиента.** Путь абсолютный, поэтому подставь свою
папку, если Open Transcribe лежит не в `D:\OpenCode Projects\OpenTranscribe`. Одинаковый JSON
подходит для Claude Desktop (`%APPDATA%\Claude\claude_desktop_config.json`)
и Cursor (`%USERPROFILE%\.cursor\mcp.json`):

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

`OpenTranscribe.exe` должен быть запущен: мост только пересылает команды в его pipe.

**Всегда:** ответ содержит `ok: true` или `ok: false` с полем `error`.
Все поля запроса явные; отсутствующее поле берётся из настроек приложения.
Если запрошенная модель недоступна, ошибка возвращается как есть.

**Папки.** В `transcribe` и `diarize` полю `input` (или элементу `files`) можно
передать папку: она раскрывается в аудио/видео файлы. По умолчанию только
верхний уровень, `"recursive": true` — вместе с вложенными. Явно указанные
файлы принимаются как раньше, без проверки расширения.

### Справочник команд

| `cmd` | Что делает |
|---|---|
| `status` | Состояние движка, GPU, Live и API |
| `options` / `models` | Списки моделей, языков, форматов, токенов имён и текущие значения по умолчанию |
| `modules` | Список модулей: статус, путь, размер, лицензия, ссылки |
| `module_download` | Скачать модуль по `id`, проверить SHA-256 и установить |
| `module_verify` | Проверить установленный модуль по `id` |
| `module_remove` | Удалить модуль по `id` (в API — без диалога подтверждения) |
| `transcribe` | Распознать один или несколько файлов |
| `diarize` | «По голосам»: распознать и разделить реплики по спикерам |
| `translate` | Перевести текст через встроенный переводчик |
| `live_start` | Запустить Live с заданными параметрами |
| `live_status` | Получить текущий текст Live и параметры (опрос) |
| `live_stop` | Остановить Live |
| `live_clear` | Очистить текст Live |
| `live_save` | Сохранить текст Live в файл |
| `cancel` | Отменить распознавание файла |
| `cancel_diarize` | Отменить «По голосам» (все файлы или один — поле `file`) |

### `status`

```json
{"cmd":"status"}
```

```json
{"ok":true,"api_enabled":true,"live_active":false,
 "status":{"gpu":"NVIDIA GeForce RTX 2060 SUPER (8 ГБ)","gpu_vendor":"NVIDIA",
           "device":"cuda","model":"—","loading":false,
           "recording":false,"cuda_ready":true,"vram_mb":8192}}
```

`model: "—"` означает, что модель ещё не загружена.

### `options` / `models`

Возвращает `whisper`, `groq`, `diarize_asr`, `voice`, `live_engines`, `formats`,
`mic_sources`, `asr_languages`, `translate_languages`, `name_tokens` и объект
`defaults` со всеми текущими настройками (языки, форматы, префиксы, model,
устройство, точность, `api_use_groq_key` и т.д.). Это самый надёжный способ
узнать, какие значения можно передавать в остальных командах.

### `modules`, `module_download`, `module_verify`, `module_remove`

```json
{"cmd":"modules"}
{"cmd":"module_verify","id":"gigaam-v3"}
{"cmd":"module_download","id":"sortformer-v21"}
{"cmd":"module_remove","id":"gigaam-v3"}
```

Каждый элемент `modules.items` содержит `id`, `group`, `title`, `purpose`,
`kind`, `status` (`installed` / `missing` / `external`), `path`, `size`,
`license`, `url`, `links` и `removable`. Для моделей `module_verify` дополнительно
возвращает `expected` и `actual` SHA-256 (статус `installed` / `mismatch`); у
распакованных рантаймов целостность проверяется по набору ожидаемых DLL.

### `transcribe` — распознать файлы

Минимальный запрос:

```json
{"cmd":"transcribe","input":"C:\\audio\\voice.ogg","language":"ru","format":"txt"}
```

Несколько файлов, шаблон имени и слияние:

```json
{"cmd":"transcribe","files":["C:\\a\\one.mp3","C:\\a\\two.mp3"],
 "name_prefix":"%date%_%md%_","format":"md",
 "merge":true,"merged_name":"интервью"}
```

**Поля запроса**

| Поле | Значение |
|---|---|
| `input` | Один **абсолютный** путь к файлу; эквивалент `files: [путь]` |
| `files` | Массив абсолютных путей (или строка путей через запятую) |
| `model` | `large-v3-turbo`, `large-v3`, `medium`, `small`, `base`, `tiny`, `groq-large-v3-turbo`, `groq-large-v3` (legacy `groq(online)`); пусто → из настроек |
| `language` | Код языка (`ru`, `en`, …), `auto` или пусто |
| `format` | `txt` (по умолчанию) или `md` |
| `translate` / `translate_to` | Перевод результата и целевой язык |
| `output_dir` | Папка результата; пусто → `temp\api_out` или закреплённая папка из настроек |
| `output_name` | Имя файла результата без расширения, только для одного файла |
| `name_prefix` / `name_suffix` | Шаблон вокруг имени исходного файла |
| `merged_name` | Имя merged-файла при `merge: true` |
| `merge` / `merge_filenames` / `merge_keep_separate` | Объединить результаты, добавить имена файлов, оставить отдельные файлы |
| `keep_original` / `keep_temp_wav` | Сохранить оригинал при переводе / временный WAV |
| `use_hotwords` / `use_initial_prompt` | Разрешить подставить личные hotwords/промпт из настроек. По умолчанию **выключено** |
| `hotwords` / `initial_prompt` | Явно переданные слова и промпт (используются в любом случае) |
| `device` / `compute_type` | `auto`, `cuda`, `cpu` / `auto`, `float16`, `int8` |
| `temperature`, `condition_on_previous_text`, `suppress_silence_hallucinations`, `repetition_penalty`, `no_speech_threshold`, `log_prob_threshold`, `compression_ratio_threshold`, `vad_enabled`, `vad_min_silence_ms`, `hotword_limit`, `hotword_weight` | Явные переопределения настроек распознавания, как во вкладке файла |
| `api_key`, `groq_prompt`, `groq_temperature`, `groq_language` | Параметры онлайн-модели Groq. Ключ из настроек используется только при `api_use_groq_key: true` |

Ответ:

```json
{"ok":true,"output_dir":"D:\\OpenTranscribe\\temp\\api_out",
 "files":[{"input":"C:\\audio\\voice.ogg","output_file":"D:\\OpenTranscribe\\temp\\api_out\\voice.txt",
           "output_stem":"voice","text":"распознанный текст","language":"ru",
           "duration":12.3,"asr_s":2.1,"model":"large-v3-turbo",
           "device":"auto","compute":"auto"}]}
```

При `merge: true` добавляется поле `merged` с `output_file` и общим `text`.
Имена файлов уникальны: если результат уже есть, добавляется суффикс `_2`, `_3`.

**Токены шаблона имени:** `%md%` (модель), `%vm%` (голосовая модель), `%lang%`,
`%date%` (`ГГГГ-ММ-ДД`), `%time%` (`ЧЧ-ММ-SS`), `%src%` (имя исходного файла).
Например, префикс `%date%_%md%_` даст `2026-11-24_gigaam_v3_situation1.txt`.

### `diarize` — «По голосам»

```json
{"cmd":"diarize","files":["C:\\audio\\dialog.mp3"],
 "asr_model":"gigaam-v3-e2e-rnnt-Q8_0.gguf","language":"ru","format":"txt"}
```

| Поле | Значение |
|---|---|
| `files` / `input` | Файлы (один или несколько) |
| `asr_model` / `model` | `gigaam-v3-e2e-rnnt-Q8_0.gguf`, `parakeet-tdt-0.6b-v3.q8_0.gguf`, локальная Whisper-модель; пусто → из настроек |
| `voice_model` / `diar_model` | Модель диаризации. Для GigaAM принудительно `diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf` |
| `language`, `format`, `translate`, `translate_to`, `keep_original` | Как в `transcribe` |
| `name_prefix`, `name_suffix`, `output_names` | Шаблон имени или явный список имён по файлам |
| `output_dir` | Папка результата; пусто → папка первого файла |
| `speaker_names` | Массив имён для `Speaker 1`, `Speaker 2`, … |

Ответ содержит `files[].text` с метками `Speaker N:` (после переименования —
заданными именами), `output_file`, `asr_model`, `voice_model`, а также общие
`output_dir`, `asr_model`, `voice_model`. Ошибка загрузки модуля не приводит к
переходу на Parakeet — это всегда явная ошибка.

### `translate`

```json
{"cmd":"translate","text":"Привет, мир!","target_lang":"en","source_lang":"ru"}
```

`translate_to` — допустимый псевдоним `target_lang`. Ответ:
`{"ok":true,"text":"Hello World!","target_lang":"en"}`.

### Live

```json
{"cmd":"live_start","engine":"whisper","language":"ru",
 "model":"large-v3-turbo","mic":"","pause_sec":2,"paragraph":false}
{"cmd":"live_status","translate":false}
{"cmd":"live_clear"}
{"cmd":"live_stop"}
{"cmd":"live_save","format":"txt","with_time":false}
```

| Команда | Поля |
|---|---|
| `live_start` | `engine` (`whisper` / `nemotron`), `model`, `neo_model`, `mic` (`""`, `__system__`, `__both__`), `language`, `pause_sec`, `paragraph`, `keep_dictation` |
| `live_status` | `language`, `translate`, `translate_to`, `format`, `with_time`, `pause_sec`, `paragraph`; возвращает `active`, `text`, `translated_text` и эти же параметры |
| `live_save` | `text` (пусто → текущий текст), `path` или `output_dir`, `format`, `with_time`, `translate`, `translate_to`, `language`; возвращает `output_file` |

Текст Live получают **опросом** `live_status`; отдельного события в канале нет.
Пока Live активен, повторный `live_start` вернёт ошибку.

### Отмена

```json
{"cmd":"cancel"}
{"cmd":"cancel_diarize"}
{"cmd":"cancel_diarize","file":"C:\\audio\\dialog.mp3"}
```

---

## Примеры

### Python (только стандартная библиотека)

```python
import json
import time

PIPE = r"\\.\pipe\LOCAL\OpenTranscribe-api"

def open_transcribe(payload):
    """Отправить запрос в запущенный Open Transcribe и вернуть ответ."""
    with open(PIPE, "w+b", buffering=0) as pipe:
        pipe.write((json.dumps(payload, ensure_ascii=False) + "\n").encode("utf-8"))
        raw = pipe.readline()
    if not raw:
        raise RuntimeError("Open Transcribe не ответил")
    answer = json.loads(raw.decode("utf-8"))
    if not answer.get("ok"):
        raise RuntimeError(answer.get("error", "неизвестная ошибка"))
    return answer

text = open_transcribe({"cmd": "transcribe",
                       "input": r"C:\audio\voice.ogg",
                       "language": "ru"})["files"][0]["text"]
print(text)

# «По голосам» через GigaAM
result = open_transcribe({"cmd": "diarize",
                         "files": [r"C:\audio\dialog.mp3"],
                         "asr_model": "gigaam-v3-e2e-rnnt-Q8_0.gguf",
                         "language": "ru"})
print(result["files"][0]["text"])

# Live: старт, опрос, остановка
open_transcribe({"cmd": "live_start", "engine": "whisper", "language": "ru"})
try:
    while open_transcribe({"cmd": "live_status"})["active"]:
        print(open_transcribe({"cmd": "live_status"})["text"], end="\r")
        time.sleep(1)
finally:
    open_transcribe({"cmd": "live_stop"})
```

### PowerShell

```powershell
$pipe = New-Object System.IO.Pipes.NamedPipeClientStream(".", "LOCAL\OpenTranscribe-api", "InOut")
$pipe.Connect(5000)
$writer = New-Object System.IO.StreamWriter($pipe)
$writer.AutoFlush = $true
$writer.WriteLine('{"cmd":"transcribe","input":"C:\\audio\\voice.ogg","language":"ru"}')
$reader = New-Object System.IO.StreamReader($pipe)
($reader.ReadLine() | ConvertFrom-Json).files[0].text
$pipe.Dispose()
```

---

## Частые ошибки

| Текст в `error` / симптом | Причина | Что делать |
|---|---|---|
| не удаётся открыть `\\.\pipe\LOCAL\OpenTranscribe-api` | Open Transcribe не запущен или клиент из другого сеанса Windows | запустить `OpenTranscribe.exe` в том же сеансе |
| `локальный API выключен в настройках` | снята галочка в Настройки → API | включить |
| `file not found: …` | путь относительный или файла нет | передавать абсолютный путь |
| `нужен input (один файл) или files (массив файлов)` | не задан файл | добавить `input` или `files` |
| `id is required` / `неизвестный модуль: …` | неверный ID модуля | взять ID из `options`/`modules` |
| `SHA-256 не совпал…` | архив повреждён или подменён | скачать заново или по запасной ссылке |
| `для онлайн-модели нужен api_key…` | выбран Groq, ключ не передан | передать `api_key` или включить `api_use_groq_key` |
| `target_lang is required` | в `translate` не указан язык | добавить `target_lang` |
| `Live уже запущен` | вторая попытка `live_start` | сначала `live_stop` |
| `bad json: …` | некорректная JSON-строка | проверить запрос |

Текст `error` технический — он для вызывающей программы и логов. Пользователю
обычно показывают нейтральное сообщение («Не удалось распознать файл»).

---

## Файлы и диагностика

Приложение портативное: рабочие файлы лежат рядом с `OpenTranscribe.exe`.

| Что | Где |
|---|---|
| Лог приложения | `temp\debug.log` |
| История распознаваний | `temp\history.json` |
| Настройки | `data\settings.json` |
| Движок | `engine\OpenTranscribe-engine.exe` |
| Чистый Python-пакет transcribe.cpp | `engine\transcribe_cpp\` (DLL внутри нет) |
| Скачанные модули | `engine\modules\models\`, `engine\modules\runtime\`, старые NeMo — в `engine\neo\` |
| Каталог модулей | `engine\modules.json` |
| Модели Faster Whisper (по умолчанию) | `%USERPROFILE%\.cache\huggingface` |
| Neo-ассеты (старый путь) | `engine\neo\` |

Минимум для переноса: `OpenTranscribe.exe` и папка `engine`. **ffmpeg** нужен для
файлов; если его нет в PATH и нет `engine\ffmpeg.exe`, приложение скачивает его
при первом запуске. Python устанавливать не нужно.

## Примечания

- API использует **тот же путь, что и интерфейс**: те же движки, настройки и
  формат результата. Отличие только в том, что запускает программа.
- Запросы API **не попадают в историю** и **не меняют настройки** приложения.
- Горячие слова, начальный промпт и ключ Groq по умолчанию внешним программам
  **не отдаются** (`api_use_hotwords`, `api_use_initial_prompt`,
  `api_use_groq_key`).
- Движок обрабатывает распознавание последовательно; параллельные запросы ждут
  своей очереди. Опрос `live_status` работает независимо.
- Сеть нужна только для скачивания модулей/ffmpeg, перевода, онлайн-модели Groq
  и загрузки моделей Faster Whisper при первом использовании.
