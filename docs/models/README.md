# Спецификации моделей и рантаймов Open Transcribe

Заведено **29.11.2026**. Это справочник, а не план работ: здесь фиксируется,
**какая модель что умеет, через какой рантайм запускается, какие параметры
ей реально передаются и почему**. Нужно, чтобы через полгода можно было
посмотреть, почему настройка есть для одной модели и её нет у другой, и
решить, стоит ли её добавить.

Продуктовый код при создании этого раздела не менялся.

## Как читать

Маркеры наследуются из [../README.md](../README.md):

- **[код]** — прочитано в исходниках Open Transcribe, есть ссылка `файл:строка`;
- **[библиотека]** — из документации/исходников transcribe.cpp, NeMo-Speech.cpp,
  faster-whisper, onnx-asr, GigaAMGUI;
- **[план]** — принятое решение, но в коде ещё нет;
- **[не проверено]** — нужно замерить или выбрать;
- **[замер]** — измерено на нашем корпусе/железе, с указанием даты.

Правило: если `[не проверено]` превращается в измерение, обновляй запись и
ставь дату. Не удаляй старые варианты моделей — добавляй новые строки.

## Индекс

| Файл | О чём |
|---|---|
| [runtimes.md](runtimes.md) | Пять рантаймов: transcribe.cpp/ggml, nemo-speech.cpp, CTranslate2/faster-whisper, Groq API, ONNX Runtime + onnx-asr (план). Почему выбран каждый. |
| [parameter-matrix.md](parameter-matrix.md) | Главная таблица: какой параметр куда доходит, а куда нет, и почему. Отвечает на вопрос «почему настройка только для одной модели». |
| [gigaam-v3-e2e-rnnt.md](gigaam-v3-e2e-rnnt.md) | Текущий Q8_0 GGUF-вариант GigaAM v3 — основной в «По голосам». |
| [gigaam-v3-onnx-planned.md](gigaam-v3-onnx-planned.md) | Планируемые FP32/INT8 ONNX-варианты той же модели. |
| [sortformer-v21.md](sortformer-v21.md) | Диаризация Sortformer v2.1 Q8_0, работающая с GigaAM. |
| [nemo-family.md](nemo-family.md) | Parakeet TDT v3, Sortformer v2, Nemotron ASR, Nemotron Diarization + рантаймы NeMo CPU/CUDA. |
| [whisper-family.md](whisper-family.md) | Faster Whisper large-v3-turbo и large-v3, CTranslate2, VAD, CUDA-дополнение. |
| [groq.md](groq.md) | Облачный Groq: что он вообще принимает и чего не умеет. |
| [silero-vad.md](silero-vad.md) | Три варианта VAD и параметры longform-нарезки. |

## Связь с другими документами

- [../GIGAAM_DIARIZATION_PLAN.md](../GIGAAM_DIARIZATION_PLAN.md) — что именно
  догружаем в GigaAM-ветку.
- [../01-recognition-settings.md](../01-recognition-settings.md) — смысл
  параметров распознавания.
- [../02-api-and-settings.md](../02-api-and-settings.md) — что уходит в локальный
  API, а что остаётся внутренним.
- `engine/modules.json` — единственный источник URL, SHA-256 и размеров
  скачиваемых файлов.
