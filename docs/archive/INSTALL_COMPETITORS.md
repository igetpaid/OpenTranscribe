# Установка конкурентов для замеров

Папки и скрипты уже созданы в `D:\AI_Programs\Transribtion_models`. Это **вне репозитория Boltun**,
чтобы большие модели и дистрибутивы не попадали в git.

```
D:\AI_Programs\Transribtion_models\
├─ _common.ps1              общие функции: скачивание, SHA-256, поиск .exe, запуск
├─ install_all.cmd          запускает все три установки по очереди
├─ README.txt               краткая инструкция на русском
├─ Buzz\
│  ├─ install.cmd
│  ├─ install_buzz.ps1
│  └─ app\                  сюда встанет Buzz
├─ Vibe\
│  ├─ install.cmd
│  ├─ install_vibe.ps1
│  └─ app\                  сюда встанет Vibe
└─ GigaAMGUI\
   ├─ install.cmd
   ├─ install_gigaam.ps1
   └─ app\                  сюда распакуется офлайн-сборка с моделями
```

## Запуск

Один раз:

```
D:\AI_Programs\Transribtion_models\install_all.cmd
```

Или точечно:

```
D:\AI_Programs\Transribtion_models\Buzz\install.cmd
D:\AI_Programs\Transribtion_models\Vibe\install.cmd
D:\AI_Programs\Transribtion_models\GigaAMGUI\install.cmd
```

## Что делает скрипт

1. Скачивает нужный ассет с официального GitHub Releases (curl.exe с докачкой).
2. Проверяет SHA-256 из GitHub API. Если хэш не совпал — падает с понятным сообщением.
3. Устанавливает/распаковывает в `app` внутри папки программы.
4. Запускает найденный `.exe`.

Тихие флаги подобраны по исходникам самих проектов:

- Buzz — Inno Setup: `/VERYSILENT /NORESTART /SUPPRESSMSGBOXES /CURRENTUSER /DIR=...`;
- Vibe — Tauri NSIS: `/S /D=...`;
- GigaAMGUI — портативный архив, распаковка через 7-Zip (если есть) или `Expand-Archive`.

## Ход установки

Первый запуск (вручную) скачал `Buzz-1.4.5-windows.exe`, но на `Buzz-1.4.5-windows-1.bin`
оборвался на ~85% с ошибкой `curl: (56) schannel: server closed abruptly (missing close_notify)`.

После этого загрузчик `_common.ps1` усилен:

- `--http1.1` и `--ssl-no-revoke` — обход ошибки Schannel на больших файлах GitHub Releases;
- `--continue-at -` — докачка с уже скачанного места (1,7 ГБ не удалялся);
- 6 попыток с нарастающими паузами, `--retry-all-errors`, `--speed-time 60 --speed-limit 10240`;
- если после успешной загрузки хэш не сошёлся — файл удаляется и качается заново один раз.

Повторная установка всех трёх программ выполнена в фоне через `install_all_silent.ps1`.
Результат 24.11.2026:

- Buzz v1.4.5 — установлен в `Buzz\app`, процесс `Buzz.exe` запущен;
- Vibe v3.3.8 — установлен в `Vibe\app`, процесс `vibe.exe` запущен;
- GigaAMGUI v2.6.9 — offline-сборка распакована в `GigaAMGUI\app`, процесс
  `GigaAMTranscriber-windows-x64.exe` запущен, папка `models` рядом с exe.

Все SHA-256 совпали. Лог: `D:\AI_Programs\Transribtion_models\install.log`.

## Проверка после установки

- Buzz: `Buzz\app\Buzz.exe`
- Vibe: `Vibe\app\vibe.exe`
- GigaAMGUI: `GigaAMGUI\app\GigaAMTranscriber*.exe`

Если `.exe` не нашёлся, скрипт пишет warning, но не падает — запустите программу вручную из папки `app`.
Подробности по версиям, размерам, хэшам и ссылкам — в `COMPETITORS.md`.
