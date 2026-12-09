# Groq (облачный Whisper)

Статус: работает как опция «онлайн». Спецификация составлена 29.11.2026.

## Что это [код]

`engine/transcribe_groq.py`:

- endpoint `https://api.groq.com/openai/v1/audio/transcriptions` (`33`);
- лимит файла `MAX_FILE_MB = 24` (`34`);
- если файл больше 24 МБ или длиннее 7200 с — перекодирование в MP3 с битрейтом
  64k / 32k / 24k по длительности (`120-136,282-289`);
- модель по умолчанию `--groq-model whisper-large-v3-turbo` (`239-256`),
  ключ через `--api-key`.

## Параметры [код]

Из Rust (`state.rs:3030-3055` и `3310-3332`) приходят только:
`--api-key`, `--groq-model`, `--audio`, `--output-dir`, `--output-name`,
`--claimed-name`, `--format`, `--language`, `--prompt`, `--temperature`,
`--signal-file`, `--translate`, `--translate-to`, `--keep-original`,
`--keep-temp-wav`.

В multipart-форму превращаются `language`, `prompt`, `temperature`
(`transcribe_groq.py:139-160`).

## Чего НЕТ

Локальных весов, VAD, word timestamps, speaker labels, `num_speakers`,
`condition_on_previous_text`, hotwords как отдельного механизма [поиск по коду].

Поэтому:

- кастомная VAD/longform-нарезка для GigaAM сюда не переносится;
- если резать аудио для Groq, это будут несколько облачных запросов и другая
  стоимость/лимиты — отдельное решение, не часть текущей правки.

## Настройки в UI [код]

`groq_api_key`, `groq_prompt_mode`, `groq_use_hotwords`, `groq_temperature`,
`groq_language` (`settings.rs:458-461,470`) редактируются на вкладке «Online»
(`SettingsView.tsx:465-485,512-553`).
