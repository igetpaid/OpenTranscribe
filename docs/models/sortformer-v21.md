# Sortformer Diarizer 4spk v2.1 Q8_0

Статус: **работает**, диаризация для GigaAM «По голосам». Спецификация
составлена 29.11.2026.

## Идентификация [код / библиотека]

| Поле | Значение | Источник |
|---|---|---|
| Назначение | «кто что сказал»; не расшифровывает речь | transcribe.cpp `docs/models/diar_streaming_sortformer_4spk-v2.1.md:6-21` |
| Файл | `diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf` | `engine/modules.json:29` |
| Размер | 139 310 336 байт (~133 МиБ) | `engine/modules.json:32` |
| SHA-256 | `a5dacdc650790266c7a362e54e6bf51952015487edaa606c4e11632bc32442a9` | `engine/modules.json:31` |
| Лицензия | NVIDIA Open Model License | `engine/modules.json:33`, upstream doc:27 |
| Рантайм | transcribe.cpp, роль `DIARIZE` | `engine/transcribe_cpp/__init__.py:985-1016` |
| Настройка | подставляется принудительно для GigaAM | `local_api.rs:754-756` |

## Что умеет [библиотека]

- потоковые сегменты `t0_ms / t1_ms / speaker_id`, до **4 спикеров**
  (архитектурный предел; сверх четырёх голоса сливаются в 4 слота);
- метки — в порядке появления, стабильны внутри записи, но **нет сопоставления
  личностей между записями**;
- DER на AMI IHM test: F32 14,59 %, F16 14,23 %, Q8_0 14,73 % upstream;
- только near-reference кванты: F32 471 МБ, F16 237 МБ, Q8_0 139 МБ;
  k-кванты отозваны, так как могут переставить метки спикеров.

Не умеет: транскрибировать, принимать `num_speakers`, сопоставлять спикеров
между файлами.

## Как мы запускаем [код]

`diarize_gigaam.py:132-142`:

```python
with transcribe_cpp.Model(args.diar_model, backend="auto") as model:
    with model.diarize_session() as session:
        turns = sorted(session.run(
            pcm,
            family=transcribe_cpp.SortformerDiarizeOptions(
                preset="very_high_latency"
            ),
        ), key=lambda t: t.t0_ms)
```

`preset` — единственная настройка семейства: `default` (как в чекпоинте),
`very_high_latency` (~30 с lookahead, офлайн-режим; выбран у нас),
`low_latency` (~1 с, дороже) [библиотека: `transcribe_cpp/__init__.py:985-1016`].

## Число спикеров [план]

У Sortformer нет `num_speakers`: модель сама предсказывает ID. GigaAMGUI тоже
запрещает сочетать `num_speakers` с `sortformer` (`docs/API.md:127-128`).

Возможные подходы:

1. пост-объединить кластеры до N после `session.run`;
2. честно ответить «не поддерживается», как у конкурента;
3. проверить Sortformer v3 (до 8 спикеров) как отдельный вариант.

Пока ни один не реализован. По умолчанию остаётся авто.

## Наш замер [замер 24-29.11.2026]

С GigaAM v3 Q8 на трёх диалогах: **2 / 2 / 2 спикера** — совпадает с эталоном.
Среднее WER 12,92, CER 8,27. Для сравнения GigaAMGUI AUTO (PyAnnote +
WeSpeaker) дал 4 / 4 / 5 спикеров при WER 14,20. Вывод: по структуре диалога
наш вариант лучше, хотя метрика WER этого не видит.
