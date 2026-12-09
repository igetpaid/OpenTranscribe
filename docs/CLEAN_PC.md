# Запуск на чистом ПК / подготовка к GitHub

## Что лежит в репозитории (исходники)
- `desktop/` — Tauri + React UI (Rust + TypeScript)
- `engine/` — Python-движок и скрипты распознавания
- `engine/modules.json` — каталог скачиваемых моделей/рантаймов (URL + SHA-256 + размер)
- `Build.bat` — сборка/проверка/деплой/запуск одной командой
- `docs/` — документация

Не коммитятся (см. `.gitignore`): `desktop/node_modules`, `desktop/src-tauri/target`, `engine/.venv`, `engine/_internal`, `engine/dist`, `engine/build`, `engine/modules` (скачанные модели), `engine/neo/bin|archives|*.gguf`, `engine/cuda`, `data/` (локальные настройки), `temp/`, локальные `*.exe`/`*.lnk`.

`engine/yt-dlp.exe` оставлен в репозитории (файл < 100 МБ) — нужен для загрузки по ссылкам.

## Что нужно на чистом Windows ПК для сборки
1. **Node.js + npm** (для `desktop/`).
2. **Rust toolchain** (stable, MSVC target) + зависимости Tauri для Windows.
3. **Python 3.11 x64** (рекомендуется) и venv в `engine/.venv` с зависимостями движка.
4. **Visual C++ / WebView2** (обычно уже есть в Windows 10/11; WebView2 нужен Tauri).

Сборка: запустить `Build.bat` из корня проекта. Он сам ставит npm deps, собирает engine (PyInstaller), проверяет Neo-ассеты, собирает Tauri, копирует exe в корень и запускает приложение.

## Что скачивается при работе (не хранится в Git)
Скачивается по требованию/при использовании (источники и SHA-256 заданы в `engine/modules.json` или в коде):

- **FFmpeg** — авто-проверка/скачивание при старте/нужде (BtbN/Gyan GitHub). Нужен для медиа.
- **Whisper модели (faster-whisper)** — скачиваются при первом использовании выбранной модели (Hugging Face / механизм faster-whisper).
- **GigaAM v3 / Sortformer / transcribe.cpp runtime** — через каталог модулей (`engine/modules.json`, Hugging Face / GitHub releases).
- **NeMo Parakeet/Nemotron/Sortformer + nemo-speech runtime** — через каталог/Neo-механику (Hugging Face / GitHub releases NVIDIA/NeMo).
- **CUDA addon для Whisper (cuBLAS/NVRTC)** — только по явному действию (скачивание с PyPI), только для NVIDIA.
- **yt-dlp** — уже лежит в `engine/yt-dlp.exe`; при необходимости обновлять вручную/отдельным процессом.

## Ограничение GitHub 100 МБ
- Крупные модели/рантаймы/`cublasLt64_12.dll`/CUDA/Neo gguf **не коммитить**.
- В git держать только исходники, скрипты, `modules.json`, мелкие ресурсы, `yt-dlp.exe` (<100 МБ).
- Для полностью офлайн-установки нужен отдельный релиз-пакет (Release/архив) с предзагруженными моделями.

## Известные риски на другом ПК
- Нет интернета/заблокирован Hugging Face/GitHub/PyPI → скачивание моделей/рантаймов/CUDA не пройдёт. Нужны запасные зеркала/fallback (в плане).
- Нет NVIDIA/CUDA драйвера → GPU-ускорение Whisper недоступно, использовать CPU/совместимый вариант.
- Нет WebView2/VC++ runtime → Tauri-приложение может не запуститься.
- Антивирус может блокировать распаковку/запуск exe.

## Перед заливкой на GitHub
1. Проверить, что `data/`, `engine/_internal/`, `engine/dist/`, `engine/build/`, `engine/.venv/`, `desktop/node_modules/`, `desktop/src-tauri/target/`, модели и локальные `*.exe` не попадают в git.
2. Не коммитить личные настройки (`data/settings.json`, hotwords/exclusions).
3. Коммитить исходники + `Build.bat` + `engine/modules.json` + `docs/`.
4. Для проверки на другом ПК: клонировать репо, установить зависимости для сборки, запустить `Build.bat`.
