# Рантаймы: что запускает модели и почему

| Рантайм | Где в коде | Модели | Что даёт | Ограничение | Почему мы его используем |
|---|---|---|---|---|---|
| **transcribe.cpp 0.4.2 / ggml** [код] | `engine/diarize_gigaam.py:23-46`, `engine/transcribe_cpp/`, модуль `transcribe-runtime` в `engine/modules.json:39-63` | GigaAM-v3 e2e-rnnt Q8_0, Sortformer v2.1 Q8_0 | GGUF, CPU + Vulkan, токен-таймкоды, внутренние окна до 25 с для GigaAM, отдельная модель Silero VAD | GigaAM в этом рантайме не умеет перевод, стриминг, VAD и диаризацию [библиотека] | Компактный (DLL ~18 МБ), не требует PyTorch, на RTX 2060 SUPER выбирается Vulkan [код: modules.json:44] |
| **nemo-speech.cpp 0.3.0** [код] | `desktop/src-tauri/src/neo.rs:274-327,1011,1394-1396`, модули `nemo-runtime-cpu/cuda` в `modules.json:128-163` | Parakeet TDT v3, Sortformer v2, Nemotron ASR, Nemotron Diarization | GGUF, CPU/CUDA, word time offsets и speaker labels при `diarize`, endpointing; в сборках из исходников — Vulkan/Metal | `max_speaker_count` в `RecognitionOptions` не заполняется [код: neo.rs:212] | Официальный рантайм NVIDIA, отдельные CPU (8,7 МБ) и CUDA (~500 МБ) сборки, C ABI + CLI |
| **CTranslate2 / faster-whisper** [код] | `engine/engine.py`, `engine/transcribe_file.py`, `engine/diarize_whisper.py`, `state.rs:1810-1866` | Whisper large-v3-turbo, large-v3 | int8/fp16/float32, Silero VAD filter, word timestamps, translation | GPU требует cuBLAS CUDA 12 + cuDNN 9 [библиотека] | Лучший баланс точности и скорости для соло-ASR; модели качаются авто |
| **Groq HTTP API** [код] | `engine/transcribe_groq.py:33-34,139-160` | `whisper-large-v3-turbo` на сервере | Нет локальных весов, один POST | Лимит файла 24 МБ, нет VAD/speaker/word-параметров в нашей реализации | Опция «онлайн» для слабых машин |
| **ONNX Runtime + onnx-asr** [план] | в репозитории отсутствует (поиск по `engine/**/*.py` не нашёл `onnxruntime`/`torch`/`onnx-asr`) | GigaAM v3 E2E RNN-T FP32/INT8, Silero VAD ONNX | Провайдеры `auto/cpu/cuda/tensorrt/coreml/directml`; `quantization="int8"`; `with_timestamps()`; VAD из коробки | Веса FP32 ~892 МБ; реальные VRAM/RAM на нашей машине **[не проверено]** | Единственный путь получить тот же стек, что у GigaAMGUI, и word-level timestamps |

## Как выбирать рантайм

**[план]** Приложение остаётся универсальным скачивателем и конфигуратором.
Автовыбор опирается на:

1. доступный акселератор: NVIDIA CUDA, DirectML, CPU, Vulkan;
2. свободную VRAM/RAM;
3. нужна ли конкретная возможность: word timestamps, VAD/longform — пока только
   у `onnx-asr`;
4. что реально скачано (`modules.rs:118-150` проверяет готовность модуля);
5. явный выбор пользователя — перекрывает авто.

Сам рантайм влияет на качество постольку, поскольку меняет точность весов и
склейку/нарезку. `ONNX Runtime` против `transcribe.cpp` — это в первую очередь
скорость, память и совместимость. Выигрыш текста идёт от fp32, VAD и
word-level stitch, а не от названия движка.

Правило: **никакого тихого фолбэка**. Недоступный рантайм = явная ошибка с
объяснением и предложением другого варианта; так уже сделано в
`modules.rs:350-374` (`ensure_sync`).

## Загрузка и проверка модулей [код]

`desktop/src-tauri/src/modules.rs`:

- каталог — `exe_dir/engine/modules.json`, fallback — `CATALOG_EMBEDDED` (67–82);
- запись содержит `sha256`, `size`, `expected`, `extract`, `links` (43–59);
- `is_ready`/`status`/`module_path` — 118–150;
- SHA-256 — 183–196; скачивание с прогрессом — 217–241; распаковка — 243–268;
- `ensure_sync` — 350–374; `verify_sync` — 376–399.

Сейчас автоматический `ensure_sync` вызван только в GigaAM-ветке:
`neo.rs:1194-1197` с `["gigaam-v3", "sortformer-v21", "transcribe-runtime"]`.

## Ссылки

- transcribe.cpp: `https://github.com/handy-computer/transcribe.cpp`, `docs/models/gigaam.md`, `docs/vad.md`.
- NeMo-Speech.cpp: `https://github.com/NVIDIA/NeMo-Speech.cpp`, `docs/cli.md`.
- faster-whisper: `https://github.com/SYSTRAN/faster-whisper`.
- onnx-asr: `https://istupakov.github.io/onnx-asr/`, `https://istupakov.github.io/onnx-asr/benchmarks/`.
- GigaAMGUI API: `https://github.com/dubr1k/GigaAMGUI/blob/main/docs/API.md`.
