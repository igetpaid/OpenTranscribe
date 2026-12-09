# Сборка Open Transcribe

## Коротко

Запустить `Build.bat` в корне проекта. Больше ничего для сборки делать не нужно.

```bat
Build.bat
```

Батник уже настроен: он сам закрывает запущенное приложение, пересобирает движок
и приложение, проверяет результат и кладёт новый `OpenTranscribe.exe` в корень проекта.

Для сборки без паузы в конце (например, из скрипта):

```bat
Build.bat --ci
```

## Что делает Build.bat

1. Закрывает запущенные `OpenTranscribe.exe` и `OpenTranscribe-engine.exe`, чтобы файлы не были заняты.
2. Собирает движок через PyInstaller в `engine\dist\OpenTranscribe-engine`.
3. Копирует движок в `engine\` и проверяет его (`verify_engine.py`).
4. Проверяет SHA-256 ассетов Neo (Nemotron Live и диаризация) из
   `engine\neo\manifest.json`. Отсутствующие файлы — не ошибка: старый путь
   Whisper собирается и без них. Несовпадение контрольной суммы — ошибка.
   Новые модули (GigaAM, Sortformer v2.1, transcribe.cpp) **не скачиваются**
   при сборке: их перечисляет `engine\modules.json` и получает пользователь
   через интерфейс или локальный API.
5. Ставит node-зависимости и собирает приложение: `npx tauri build`
   (внутри сам вызывает `npm run build` для фронтенда).
6. Копирует release-сборку в `OpenTranscribe.exe` и MCP-мост в `OpenTranscribe-mcp.exe`
   в корне проекта.
7. Обновляет ярлык `Open Transcribe.lnk` на рабочем столе. Оба exe должны лежать
   рядом: `OpenTranscribe-mcp.exe` подключается к каналу запущенного `OpenTranscribe.exe`.
8. Печатает `BUILD OK` (или `BUILD FAILED` с причиной).

## Чего делать не нужно

- **Не** запускать `npm run build` как «сборку проекта»: это только веб-часть
  в `desktop\dist`, запущенный `OpenTranscribe.exe` она не обновляет.
- **Не** запускать `npx tauri build` вручную вместо батника — можно получить
  расхождение с движком и старый exe в корне.
- **Не** копировать exe руками: батник уже копирует его куда надо.
- **Не** класть в Git `engine\modules\` (~430 МБ моделей) и архивы рантаймов:
  это пользовательские загрузки, они уже в `.gitignore`. CUDA-архив
  transcribe.cpp (~203 МБ) не нужен — скачивается только CPU+Vulkan (18 МБ).
- **Не** добавлять модели в PyInstaller: `OpenTranscribe.exe` и `OpenTranscribe-engine.exe`
  должны остаться без весов моделей и DLL transcribe.cpp.

## После сборки

`Build.bat` последним действием **запускает `OpenTranscribe.exe`** из корня проекта.
В обычном режиме перед этим показывается пауза, с `--ci` — запуск сразу.
После `BUILD OK` приложение уже открыто, отдельно запускать его не нужно.

## Модули GigaAM и transcribe.cpp

Каталог `engine\modules.json` вшивается в exe на этапе компиляции, но файл
рядом с `OpenTranscribe.exe` имеет приоритет — можно править ссылки и контрольные
суммы без пересборки. Структура загрузок:

```
engine\modules\models\   — GigaAM-v3 Q8_0, Sortformer v2.1 Q8_0
engine\modules\runtime\transcribe-native-windows-x86_64-cpu-vulkan\
                         — transcribe.dll, ggml*.dll
```

В PyInstaller попадает только чистый Python-пакет `engine\transcribe_cpp\`
(скрытый импорт в `engine\OpenTranscribe-engine.spec`). DLL грузятся из папки
скачанного рантайма через переменную `TRANSCRIBE_LIBRARY`, которую выставляет
`engine\diarize_gigaam.py`. CUDA-архив не используется: на RTX 2060 SUPER
transcribe.cpp всё равно выбирает Vulkan.

При первом запуске «По голосам» с GigaAM приложение само докачает недостающие
модули и проверит SHA-256. Статус и ручные кнопки — в
**Настройки → Скачанные модели и файлы**; то же доступно через API-команды
`modules`, `module_download`, `module_verify`, `module_remove`.

## Подпрограммы Neo (Nemotron) и старые модели

В `engine\neo\` лежат две отдельные подпрограммы: потоковый Live ASR и
диаризация (разделение голосов). Они **не заменяют** старый Whisper и включаются
только переключателем «Движок Live» в левых настройках. Parakeet и Sortformer v2
остаются доступной альтернативой для вкладки «По голосам», но по умолчанию
используется GigaAM из предыдущего раздела.

Крупные файлы (модели Q8 и готовые рантаймы NVIDIA) в Git не коммитятся:
в репозитории есть только `engine\neo\manifest.json` с URL и SHA-256. При
сборке `Build.bat` проверяет контрольные суммы тех файлов, которые уже есть
локально. Полный набор для Release проверяется командой:

```bat
powershell -NoProfile -ExecutionPolicy Bypass -File engine\neo\verify.ps1 -Strict
```

Ассеты распространяются как файлы GitHub Release (лимит Git на файл — 100 МиБ,
у Release — 2 ГБ). Лицензии моделей OpenMDW-1.1 и код Apache-2.0 сохранены в
`engine\neo\LICENSES\` и в каталогах рантайма.
