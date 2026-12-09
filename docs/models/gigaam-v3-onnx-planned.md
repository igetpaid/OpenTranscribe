# GigaAM v3 E2E RNN-T в ONNX — планируемые FP32 и INT8

Статус: **[план]**, в продуктовом коде отсутствует. Заведено 29.11.2026.

Зачем: получить стек GigaAMGUI (те же веса, `onnx-asr`, Silero VAD, word
timestamps, `num_speakers`) как отдельный вариант, не заменяя рабочий Q8_0 GGUF.

## Веса [библиотека: HF API `istupakov/gigaam-v3-onnx`, проверено 29.11.2026]

Репозиторий `https://huggingface.co/istupakov/gigaam-v3-onnx`, лицензия MIT.
Для варианта `v3_e2e_rnnt` нужны три файла:

| Квант | encoder | decoder | joint | Сумма |
|---|---:|---:|---:|---:|
| FP32 | 885 084 534 Б | 4 599 910 Б | 2 712 896 Б | 892 397 340 Б (~851 МиБ) |
| INT8 | 224 570 477 Б | 1 159 170 Б | 687 791 Б | 226 917 438 Б (~216 МиБ) |

В офлайн-сборке GigaAMGUI лежит именно FP32-набор
(`D:\AI_Programs\Transribtion_models\GigaAMGUI\app\models\hf\hub\models--istupakov--gigaam-v3-onnx`).
Готового FP16-файла в репозитории нет; fp16 встречается только в бенчмарке
TensorRT и потребует отдельной конвертации.

## Рантайм [библиотека]

- `onnx-asr`: names `gigaam-v3-e2e-rnnt`, загрузка через `load_model(...)`,
  `quantization="int8"`, `with_timestamps()`, VAD через отдельную ONNX-модель.
- ONNX Runtime providers: `auto / cpu / cuda / tensorrt / coreml / directml`.
  GigaAMGUI в API называет их `onnx_provider` (`docs/API.md:129-130`).
- GigaAMGUI использует `num_speakers` только для бэкендов `pyannote`/`onnx`;
  с `sortformer` параметр отклоняется (`docs/API.md:127-128`).

В репозитории Open Transcribe нет зависимостей `onnxruntime`, `onnx-asr`, `torch` —
поиск по `engine/**/*.py` и конфигурациям ничего не нашёл [поиск]. Значит
нужно добавить рантайм как скачиваемый модуль, а не как импорт «из коробки».

## Производительность [библиотека, НЕ наше железо]

Бенчмарк `onnx-asr` для GigaAM v3 E2E RNN-T:

| Условие | RTFx |
|---|---:|
| CPU x64 (AMD Ryzen 7 9800X3D), FP32 | 41.9 |
| CPU x64, INT8 | 42.5 |
| CUDA (RTX 5070 Ti) | 62.5 |
| CUDA (T4) | 45.9 |
| TensorRT (RTX 5070 Ti), default / fp16 | 164.7 / 170.1 |

Вывод: INT8 почти не выигрывает в скорости, его смысл — память. Переносить
эти цифры на нашу машину нельзя.

## Требования к памяти [не проверено]

Ориентиры: FP32-веса ~0,9 ГБ плюс буферы, INT8 ~0,23 ГБ, текущий GGUF Q8 ~0,27 ГБ.
Для сравнения upstream `GigaAM-v3-Streaming`: пик CUDA для INT8-энкодера 469 МБ,
процесс на CPU 928 МБ RAM. **Замер пика VRAM/RAM на целевой машине обязателен**
до финальной таблицы.

Гипотеза «INT8 ONNX даёт лучший текст, чем Q8 GGUF, при сравнимом размере»
**[не проверено]** — не выдавать за факт до A/B-прогона.

## Что нужно сделать [план]

1. Зарегистрировать оба набора весов в `engine/modules.json` с URL и SHA-256.
2. Добавить `onnx-asr` + `onnxruntime` как скачиваемый модуль.
3. Отдельный скрипт по образцу `engine/diarize_gigaam.py`, но с ONNX-бэкендом.
4. Пробросить выбор варианта из UI/API; оставить Q8 GGUF по умолчанию.
5. Замерить WER/CER, RTF, пик VRAM/RAM, число спикеров.

## Что оставляем

Текущий Q8_0 GGUF, его поведение и все уже сделанные результаты сравнения:
ONNX-вариант **добавляется**, а не заменяет его.
