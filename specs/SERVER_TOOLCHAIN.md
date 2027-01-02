# Подготовка серверной среды и Whisper

`tests/tooling/prepare-services.sh` готовит локальные HTTP-инструменты и тесты разработки. Самостоятельные серверы разворачиваются отдельно: [sync-server](../services/sync-server/README.md), [Whisper GPU](../services/whisper/README.md). Для их Docker-развёртывания запускать этот скрипт на сервере не требуется.

## Команды разработки

Из корня репозитория:

```bash
./tests/tooling/prepare-services.sh install
./tests/tooling/prepare-services.sh check
./tests/tooling/prepare-services.sh smoke
```

Агент вызывает скрипт по абсолютному пути. `install` явно устанавливает проектные инструменты и лёгкие зависимости; `check` проверяет версии, импорты, согласованность зависимостей и Rust lockfile. `smoke` декодирует синтетическую MP3 через FFmpeg и запускает изолированный Rust HTTP fixture на localhost. Whisper, PyTorch, CUDA и модель на хост этим скриптом не устанавливаются. Команда не запускает inference и не подтверждает готовность GPU.

Прежний `install --model-source ...` отклоняется до изменений окружения с инструкцией перейти на `services/whisper`. Старые файлы моделей в `.cache/mobile-tools/models/` автоматически не удаляются, но больше не используются этими командами. Формат CTranslate2 не является моделью `.pt` официального Whisper.

## Что устанавливается

- `uv 0.9.18` в bootstrap-окружение; CPython `3.12.12` через управляемую установку uv.
- `.cache/mobile-tools/services-venv`: FastAPI, Pydantic, Uvicorn, httpx, pytest и NumPy. Прямые версии — в `tests/tooling/requirements-services.txt`, зависимости с хешами — в `tests/tooling/requirements-services.lock`. Установка использует `uv pip sync`, поэтому старые ASR-пакеты в этом проектном окружении не сохраняются.
- Rust fixture `tests/tooling/server-smoke` с собственными `Cargo.lock` и `rust-toolchain.toml`.

Кеши находятся в игнорируемой `.cache/mobile-tools/`. Глобальные Python, PATH, драйверы и конфигурация Docker не меняются. Нужны `python3` с `venv`/`pip`, Cargo через rustup, компилятор C/C++ и FFmpeg с MP3 encoder. Перед офлайн-проверками установите версии Rust, указанные в `rust-toolchain.toml` нужного компонента. Скрипт не вызывает системный пакетный менеджер. Обновление Python lockfile выполняется сопровождающим явно; повторная установка использует закреплённый файл.

`apps/desktop/rust-toolchain.toml` задаёт версию Rust для Desktop и его библиотек. Для Sync Server и тестового стенда команды запускают Cargo из каталогов с их собственными `rust-toolchain.toml`. При обновлении Rust у Sync Server укажите ту же версию в его `Dockerfile`.

## Что проверяет smoke

Python создаёт секундную MP3-запись тишины через FFmpeg, декодирует её в mono 16 кГц float32 и проверяет длительность/конечность отсчётов. Временные файлы удаляются. Это проверка аудиодекодирования, а не распознавания речи.

Rust собирается из локального кеша и запускает HTTP-сервер на случайном порту `127.0.0.1`. Проверяются health и тестовая Bearer-авторизация. Это fixture, а не сервер продукта; HTTPS в нём не проверяется. Песочница может запрещать локальный bind — такой отказ нужно отличать от провала логики теста.

Мок LLM использует то же Python-окружение: [MOCK_LLM.md](MOCK_LLM.md).

## Проверка Whisper на GPU

Самостоятельный контейнер `services/whisper` использует NVIDIA GPU. Генератор конфигурации позволяет выбрать движок `openai` (официальный `openai-whisper` с CUDA/PyTorch) или `faster` (`faster-whisper`/CTranslate2), а также размер модели: `tiny`, `base`, `small`, `medium` или `large-v3`. Для NVIDIA нужны рабочий драйвер и NVIDIA Container Toolkit. Хостовый установщик эти системные компоненты не меняет. Отсутствие GPU внутри песочницы не доказывает неисправность GPU на машине развёртывания.

HTTPS, раздельные кэши моделей обоих движков, ключ и команды проверки описаны в [README Whisper](../services/whisper/README.md). Успешные unit-тесты с моками не заменяют реальный запрос к GPU-контейнеру.

`tests/tooling/server.sh` запускает проверки Sync и отдельно развёрнутого Whisper. Для проверки распознавания на синтетической речи используйте:

```bash
./tests/tooling/server.sh fixture
./tests/tooling/server.sh asr-check --whisper-dir /absolute/path/to/configured/services/whisper
```

Первая создаёт синтетическую речь, используя только `fixture`-стадию Dockerfile Whisper и FFmpeg. Вторая требует уже работающий самостоятельный Compose этой папки и отправляет синтетический MP3 в его сервис `whisper`. Она не запускает контейнеры, не меняет настройки и не обращается к `whisper` в Compose сервера синхронизации. Проверка сверяет модель ответа с `PTS_ASR_MODEL` внутри контейнера (по умолчанию `medium`) и требует непустой текст. Результат сохраняется только в игнорируемом `.cache/sync-server/fixtures/asr-result.json`.

`./tests/tooling/server.sh check-asr` запускает API-тесты Whisper без загрузки модели. `./tests/tooling/server.sh check` запускает Rust-тесты Sync с уже установленными зависимостями.

Источники: [OpenAI Whisper](https://github.com/openai/whisper), [Docker Compose GPU](https://docs.docker.com/compose/how-tos/gpu-support/), [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html), [uv Python](https://docs.astral.sh/uv/guides/install-python/).
