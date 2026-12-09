# Конкуренты: версии, ссылки, что сравнивать

Проверено через GitHub API **24.11.2026**. Это те три программы, под которые сделаны папки в
`D:\AI_Programs\Transribtion_models`. TranscriptionSuite исключён — см. `PLAN.md` §2.

## Ассеты и контрольные суммы

### Buzz v1.4.5 (опубликован 2026-08-23)

Релиз: https://github.com/chidiwilliams/buzz/releases/tag/v1.4.5

Важно из примечаний релиза: **скачать все три windows-файла и запустить `*.exe`**, .exe не подписан
(при установке: «More info → Run anyway»).

| Файл | Размер | SHA-256 |
|---|---:|---|
| `Buzz-1.4.5-windows.exe` | 4 392 262 | `523f5b04e80bc45d44559fc689d8678a181e8837791aaca5722c3ec3dd1db2e1` |
| `Buzz-1.4.5-windows-1.bin` | 2 095 607 552 | `3dfc9b57a6d37a4002f9ecb51b8658adb401ed595560d6b821e0c87a510e3633` |
| `Buzz-1.4.5-windows-2.bin` | 594 799 916 | `814b1fa89178cbb1917e000cc28f8355cd5f1228d1550124d034b4fd15f87eec` |

Установщик: **Inno Setup** (`installer.iss` в репозитории). Тихие флаги в скрипте:
`/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /CURRENTUSER /DIR=...`.

### Vibe v3.3.8 (опубликован 2026-11-21)

Релиз: https://github.com/thewh1teagle/vibe/releases/tag/v3.3.8

| Файл | Размер | SHA-256 |
|---|---:|---|
| `vibe_3.3.8_x64-setup.exe` | 44 869 408 | `0dc1d82390fa2dc51d5a25cbcebc96ba7818f5711e3dc4ec0e727f0d91bcabdd` |

Установщик: **Tauri NSIS** (`desktop/src-tauri/tauri.conf.json`, `targets: ["nsis", ...]`).
Тихие флаги: `/S /D=D:\AI_Programs\Transribtion_models\Vibe\app` — `/D` должен быть последним и без кавычек.

### GigaAMGUI v2.6.9 (опубликован 2026-11-20)

Релиз: https://github.com/dubr1k/GigaAMGUI/releases/tag/v2.6.9

Берём **офлайн-сборку**, чтобы не зависеть от сети и HF-токена:

| Файл | Размер | SHA-256 |
|---|---:|---|
| `GigaAMTranscriber-windows-x64-offline.zip` | 1 247 677 637 | `9a4d87f08bb82751d58bef7442d633e14ecfd6d224f915c30d0cb86f51354800` |

Это портативная сборка: распаковать целиком и запускать `.exe` из распакованной папки;
модели ищутся рядом. **Путь к папке с моделями не должен содержать кириллицу** — выбранный путь
`D:\AI_Programs\Transribtion_models` этому удовлетворяет.

Офлайн-набор содержит базовую ONNX-цепочку: распознавание, VAD, диаризация PyAnnote + WeSpeaker.
Sortformer качается при первом использовании (~470 МБ), но токен не нужен.

## Что уже умеет GigaAMGUI (важно для честного сравнения)

Из `README.md` проекта:

- экспорт `txt` / `md` / `srt` / `vtt`, таймкоды, метки говорящих;
- три способа диаризации: pyannote, ONNX, **NVIDIA Sortformer v2.1**;
- Live: микрофон, системный звук, оба сразу, оверлей, диаризация «на лету»;
- **REST API, совместимый с OpenAI Audio API** (`/v1/audio/transcriptions`, `response_format=srt`);
- **MCP-сервер**, CLI, TUI;
- аудиопредобработка (auto/light/denoise);
- бенчмарк-скрипты `scripts/benchmark_asr_backends.py` и `scripts/benchmark_diarization_backends.py`.

То есть «у нас есть SRT/VTT, HTTP API и MCP» — **не уникальность**. Преимущество нужно искать в качестве
русской диаризации, live-стабильности, удобстве локального движка и честных замерах.

## Что мерить в первую очередь

1. **WER/CER** на одном и том же русском интервью.
2. **DER** на записи с 2 и 4 говорящими, включая перекрытия.
3. **RTF / latency first-token** в пакетном и live-режиме.
4. **RAM/VRAM** и поведение при долгой live-сессии.
5. **Качество SRT/VTT**: разбивка на фразы, тайминги, подписи спикеров.

## Источники

- https://api.github.com/repos/chidiwilliams/buzz/releases/latest
- https://api.github.com/repos/thewh1teagle/vibe/releases/latest
- https://api.github.com/repos/dubr1k/GigaAMGUI/releases/latest
- https://raw.githubusercontent.com/dubr1k/GigaAMGUI/main/README.md
- https://raw.githubusercontent.com/chidiwilliams/buzz/main/installer.iss
- https://raw.githubusercontent.com/thewh1teagle/vibe/main/desktop/src-tauri/tauri.conf.json
