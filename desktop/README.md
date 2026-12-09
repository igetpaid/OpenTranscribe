# Desktop: Tauri + React + TypeScript

Это оболочка Open Transcribe: интерфейс на React и «мост» Tauri к Rust-коду. Движок
распознавания лежит в `engine\`, а готовое приложение собирается **только**
корневым `Build.bat` — см. [BUILD.md](../BUILD.md).

## Что где лежит

| Путь | Назначение |
|---|---|
| `src\App.tsx` | Корневой компонент, загрузка настроек, выбор вкладки |
| `src\components\` | Вкладки «Распознать из файла», «По голосам», Live, история, настройки и общие элементы |
| `src\api.ts` | Вызовы Tauri-команд, константы моделей и модулей |
| `src\types.ts` | Тип `Settings` и другие общие типы |
| `src\outputNames.ts` | Шаблоны имён результата (`%md%`, `%vm%`, `%lang%`, `%date%`, `%time%`, `%src%`) |
| `src\i18n.ts` | Русские и английские подписи; приоритет — русский |
| `src-tauri\src\local_api.rs` | Общий dispatcher локального API и клиент канала для MCP |
| `src-tauri\src\http_api.rs` | Loopback HTTP на 127.0.0.1, проверка `Host`/`Origin`, CORS |
| `src-tauri\src\mcp.rs`, `src\bin\OpenTranscribe-mcp.rs` | MCP stdio-мост: инструменты ↔ команды pipe |
| `src-tauri\src\modules.rs` | Каталог `engine\modules.json`, скачивание, SHA-256, распаковка, удаление |
| `src-tauri\src\neo.rs` | Live и «По голосам»: nemo-speech.cpp и GigaAM через transcribe.cpp |
| `src-tauri\src\state.rs` | Состояние приложения, параметры API-запросов, вызовы движка |
| `src-tauri\src\settings.rs` | Настройки и значения по умолчанию |
| `src-tauri\src\commands.rs`, `lib.rs` | Регистрация Tauri-команд и модулей |
| `src-tauri\tauri.conf.json` | Сборка, ресурсы, bundle identifier |

## Команды разработчика

```bat
cd desktop
npm install
npx tsc --noEmit        :: проверка типов
npm run build           :: только веб-часть в desktop\dist
npm run dev             :: Vite-дев-сервер без Tauri IPC
npm run tauri dev       :: полное приложение в режиме разработки
```

Важно:

- `npm run build` / `npm run dev` **не обновляют** `OpenTranscribe.exe` в корне проекта.
  Для рабочей сборки запускайте `Build.bat` из корня.
- `npm run tauri dev` предполагает, что движок уже собран и доступен рядом;
  если вы меняли Rust-часть, всё равно проверяйте сборку через `Build.bat`.
- Проверка перед сдачей: `npx tsc --noEmit`, `cargo check --release`,
  `cargo test --release --lib`, затем `Build.bat --ci`.

## Локальный API и модули

Полное описание команд, параметров и примеров — в корневом
[README.md](../README.md). В интерфейсе им соответствуют:

| API | Интерфейс |
|---|---|
| `transcribe` | Вкладка «Распознать из файла» |
| `diarize` | Вкладка «По голосам» |
| `live_start` / `live_status` / `live_stop` / `live_clear` / `live_save` | Вкладка «Live» |
| `modules`, `module_download`, `module_verify`, `module_remove` | Настройки → «Скачанные модели и файлы» |
| `options` | Списки моделей/языков и значения по умолчанию из настроек |

Транспорты: `\\.\pipe\LOCAL\OpenTranscribe-api`, стандартный MCP Streamable HTTP
`POST http://127.0.0.1:8765/mcp` (по умолчанию выключен; простой `/api` оставлен
для скриптов) и `OpenTranscribe-mcp.exe` по stdio. Pipe и `/api` используют один
`handle_line`; MCP-мост пересылает `tools/call` в тот же pipe. MCP не грузит свою
модель — VRAM не расходуется. В `transcribe`/`diarize` можно передать папку в
`input`/`files` (`recursive: true` — со вложенными).

Все параметры запроса явные; пропущенные берутся из настроек. Тихий фолбэк на
другую модель или движок запрещён.

## Правила для изменений интерфейса

- Новые подписи добавляются сразу в русский и английский блоки `i18n.ts`.
- Переиспользуйте существующие компоненты и стили; новый визуальный язык и
  логотип создавайте только после явного запроса.
- Не добавляйте в репозиторий веса моделей, DLL и архивы рантаймов: модули
  скачиваются пользователем и перечислены в `engine\modules.json`.
