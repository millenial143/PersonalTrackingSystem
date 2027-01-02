<!-- docs-id: settings/sync -->
## Настройки Sync Server

Параметры задаёт `configure.py` из комплекта Sync Server. Значения по умолчанию ниже относятся к первому запуску. [Установка и подключение Desktop](#/docs/server/sync).

<!-- docs-id: settings/sync/address -->
### Адрес, интерфейс и порты

| Параметр | По умолчанию | Назначение |
| --- | --- | --- |
| <!-- docs-id: settings/sync/address/host --> `--address` | `localhost` | Домен или IP в сертификате. Клиенты используют это же имя или IP в HTTPS-адресе. |
| <!-- docs-id: settings/sync/address/bind --> `--bind` | `127.0.0.1` | IP интерфейса для входящих соединений. `127.0.0.1` допускает соединения только с того же хоста. Сетевой IP ограничивает публикацию этим интерфейсом. `0.0.0.0` слушает все IPv4-интерфейсы. |
| <!-- docs-id: settings/sync/address/https-port --> `--https-port` | `18000` | Порт HTTPS для Desktop и Android. Если он отличается от `443`, укажите его в адресе клиента. |
| <!-- docs-id: settings/sync/address/http-port --> `--http-port` | `18080` | Порт для публичного TLS и ACME. Он отличается от HTTPS-порта. |
| <!-- docs-id: settings/sync/address/compose-project --> `--project` | Предыдущее имя или `pts-sync` | Имя Compose-проекта определяет имена постоянных томов. Его меняют только при создании отдельного стека. |

<!-- docs-id: settings/sync/tls -->
### Режим TLS

`--tls internal` используется по умолчанию. Он подходит для IP и внутреннего домена. Каждый клиент добавляет публичный корневой сертификат Caddy в список доверенных для этого соединения.

`--tls public` подходит для публичного DNS-имени. Обычно Caddy публикуют на `443` и `80`. Если локальные порты отличаются, настройка маршрутизатора должна доставлять входящие `80` и `443` на нужные порты Caddy. Публичный DNS должен указывать на сервер. Устройство использует системное хранилище доверия. [Требования Caddy для HTTPS](https://caddyserver.com/docs/automatic-https#overview).

<!-- docs-id: settings/sync/ca-certificate -->
### Сертификат CA для Desktop и Android

При `internal` клиенту требуется публичный корневой сертификат **самого Sync Server**. После [экспорта с Caddy](#/docs/server/caddy) добавьте файл в настройках синхронизации каждого клиента. Адрес клиента должен совпадать с именем или IP в сертификате. При `public` поле CA остаётся пустым.

CA Whisper и LLM gateway нужны другим соединениям. Они задаются на Sync Server, а клиентские приложения получают только публичный CA Sync Server.

<!-- docs-id: settings/sync/device-key -->
### Ключи устройств

Ключ `desktop` даёт Desktop доступ к синхронизации базы. Ключ `mobile` даёт Android доступ к мобильным операциям. Для каждого устройства выпускается свой ключ. Приложение использует значение поля `key`. Поле `device_id` нужно для отзыва через `pts-sync-server revoke DEVICE_UUID`. Сервер хранит хеш ключа.

<!-- docs-id: settings/sync/processing -->
### Подключение Whisper и LLM gateway

| Параметр | По умолчанию | Назначение |
| --- | --- | --- |
| <!-- docs-id: settings/sync/processing/asr-url --> `--asr-url` | Пусто | Базовый HTTPS-адрес Whisper без `/v1/transcribe`. Пустое значение выключает распознавание. |
| <!-- docs-id: settings/sync/processing/llm-url --> `--llm-url` | Пусто | HTTPS-адрес LLM gateway без пути. Если указан адрес, Compose запускает внутренний processor. |
| <!-- docs-id: settings/sync/processing/asr-key --> `PTS_ASR_KEY` | Пусто | Ключ из комплекта Whisper. В диалоге вводится скрыто. Для автоматической настройки передаётся через окружение. |
| <!-- docs-id: settings/sync/processing/llm-key --> `PTS_LLM_KEY` | Пусто | Ключ из комплекта LLM gateway. Конфигуратор сохраняет его как `PTS_LLM_GATEWAY_KEY` в `processor.env`. |
| <!-- docs-id: settings/sync/processing/asr-ca --> `--asr-ca` | Системные CA | Путь к публичному CA Whisper. Конфигуратор сохраняет копию как `asr-ca.pem`. |
| <!-- docs-id: settings/sync/processing/llm-ca --> `--llm-ca` | Системные CA | Путь к публичному CA LLM gateway. Конфигуратор сохраняет копию как `llm-ca.pem`. |
| <!-- docs-id: settings/sync/processing/processing-ca --> `--processing-ca` | Пусто | Прежний общий CA. Используется, если для конкретного сервиса не задан отдельный аргумент CA. Пустая строка отдельного аргумента выбирает системные CA. |
| <!-- docs-id: settings/sync/processing/gpu-mode --> `--gpu-mode` | `dedicated` | Отдельные GPU и одновременная работа этапов. При `shared` Sync группирует обработку по этапам, чтобы передавать одну GPU между сервисами. |
| <!-- docs-id: settings/sync/processing/llm-timeout --> `--llm-timeout-seconds` | `1800` | Сколько секунд Sync ждёт processor. При подключённом processor значение должно быть больше 30. Его собственный таймаут на 30 секунд короче, максимум 1770 секунд. |
| <!-- docs-id: settings/sync/processing/allow-http --> `--allow-processing-http` | Выключен | Разрешает HTTP до обработчиков. Применяется только при явно настроенном доверенном сетевом соединении. |
| <!-- docs-id: settings/sync/processing/llm-protocol --> `--llm-protocol` | `processor` | Единственный поддерживаемый протокол. Аргумент оставлен для прежних команд. |

Processor обращается к LLM gateway по адресу из `processor.env`. Sync обращается к processor внутри сети Compose, используя отдельный ключ `PTS_PROCESSOR_KEY`. Конфигуратор создаёт и сохраняет этот ключ автоматически.

<!-- docs-id: settings/sync/configuration -->
### Файлы конфигурации

`--output` выбирает другую полную папку самостоятельного комплекта. По умолчанию конфигуратор использует свою папку. `--non-interactive` принимает параметры из аргументов и окружения. Если конфигурация уже существует, ввод `y` требуется в обоих режимах.

| Файл | Содержимое |
| --- | --- |
| <!-- docs-id: settings/sync/configuration/compose --> `compose.yaml` | Контейнеры, сети и постоянные тома. |
| <!-- docs-id: settings/sync/configuration/env --> `.env` | Имя Compose-проекта. |
| <!-- docs-id: settings/sync/configuration/caddyfile --> `Caddyfile` | Адрес Caddy и параметры TLS. |
| <!-- docs-id: settings/sync/configuration/runtime-env --> `runtime.env` | Адреса и ключи, которые получает Sync Server. |
| <!-- docs-id: settings/sync/configuration/processor-env --> `processor.env` | Ключ processor, адрес и ключ LLM gateway. Появляется при заданном LLM URL. |

После изменения конфигурации Compose пересоздаёт контейнеры при `docker compose up -d --build --force-recreate`. Тома сохраняют данные. Файлы с ключами хранятся вне репозитория. Compose передаёт значения из файлов обработки без интерполяции через `env_file: format: raw`. [Версии и форматы env_file](https://docs.docker.com/compose/how-tos/environment-variables/set-environment-variables/#use-the-env_file-attribute).
