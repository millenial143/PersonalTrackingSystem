<!-- docs-id: settings/processing -->
## Настройки обработки записей

Whisper превращает запись в текст. Processor обрабатывает расшифровку по правилам PTS и вызывает Ollama через LLM gateway. Подключение адресов, ключей и CA описано в [настройках Sync Server](#/docs/settings/sync/processing).

<!-- docs-id: settings/processing/whisper -->
### Whisper

| Параметр | По умолчанию | Назначение |
| --- | --- | --- |
| <!-- docs-id: settings/processing/whisper/address --> `--address`, `--bind` | `localhost`, `127.0.0.1` | Адрес сертификата и входящий интерфейс. Задайте сетевой IP, доступный из контейнера Sync, и интерфейс, который принимает это соединение. |
| <!-- docs-id: settings/processing/whisper/ports --> `--https-port`, `--http-port` | `18001`, `18081` | Порт HTTPS и HTTP-порт для публичного TLS. |
| <!-- docs-id: settings/processing/whisper/tls --> `--tls` | `internal` | `internal` использует CA Caddy, `public` требует публичного DNS-имени и доступных портов для ACME. |
| <!-- docs-id: settings/processing/whisper/compose-project --> `--project` | Предыдущее имя или `pts-whisper` | Имя стека и постоянных томов. |
| <!-- docs-id: settings/processing/whisper/engine --> `--engine` | Предыдущее значение или `openai` | `openai` или `faster`. Оба движка используют CUDA. |
| <!-- docs-id: settings/processing/whisper/model --> `--model` | Предыдущее значение или `medium` | `tiny`, `base`, `small`, `medium` или `large-v3`. Модели отличаются по требованиям к памяти и качеству распознавания. |
| <!-- docs-id: settings/processing/whisper/gpu-device --> `--gpu-device` | Пусто | Индекс или UUID одной NVIDIA GPU. При пустом значении Docker выделяет одну доступную карту. |
| <!-- docs-id: settings/processing/whisper/gpu-mode --> `--gpu-mode` | Предыдущее значение или `dedicated` | `shared` координирует использование карты с Ollama. |
| <!-- docs-id: settings/processing/whisper/gpu-state-dir --> `--gpu-state-dir` | Предыдущий каталог или `/srv/pts/gpu0` в диалоге | Абсолютный путь общего каталога при `shared`. |
| <!-- docs-id: settings/processing/whisper/init-gpu-state --> `--init-gpu-state` | Выключен | Первичная инициализация пустого каталога. |
| <!-- docs-id: settings/processing/whisper/api-key --> `PTS_ASR_KEY` | Сохранённое значение или случайный ключ | Ключ доступа для Sync Server. Можно задать скрытым вводом или через окружение. |
| <!-- docs-id: settings/processing/whisper/configure --> `--output`, `--non-interactive` | Папка скрипта, выключен | Папка самостоятельного комплекта и режим передачи параметров аргументами. |

Конфигуратор сохраняет имя проекта, ключ, движок и модель при повторной настройке, если новые значения не переданы. Остальные параметры нужно сверить. Модель загружается при первом запросе, поэтому ответ `/health` ещё не подтверждает, что Whisper распознаёт речь.

<!-- docs-id: settings/processing/llm -->
### LLM gateway и Ollama

| Параметр | По умолчанию | Назначение |
| --- | --- | --- |
| <!-- docs-id: settings/processing/llm/address --> `--address`, `--bind` | `localhost`, `0.0.0.0` | Адрес сертификата и входящий интерфейс. Processor использует сетевой адрес, совпадающий с сертификатом. |
| <!-- docs-id: settings/processing/llm/ports --> `--https-port`, `--http-port` | `18002`, `80` | Порт HTTPS и HTTP-порт для публичного TLS. |
| <!-- docs-id: settings/processing/llm/tls --> `--tls` | `internal` | Для внутреннего TLS processor получает публичный CA шлюза. Для `public` нужны публичное DNS-имя и доступные порты для ACME. |
| <!-- docs-id: settings/processing/llm/compose-project --> `--project` | Предыдущее имя или `pts-llm` | Имя стека и постоянных томов. |
| <!-- docs-id: settings/processing/llm/model --> `--model` | Предыдущее имя или `phi4` | Имя модели в Ollama. `ollama list` показывает фактически доступные модели. |
| <!-- docs-id: settings/processing/llm/models-directory --> `--models-directory` | Предыдущий каталог или том Compose | Путь к существующему хранилищу Ollama с `blobs` и `manifests`. Контейнер подключает каталог только для чтения. В диалоге `-` возвращает использование тома. |
| <!-- docs-id: settings/processing/llm/context --> `--context` | `4096` в релизе `0.2.0` | Размер контекста в токенах. Больший контекст требует больше памяти. Допустимо от `128` до `16384`. |
| <!-- docs-id: settings/processing/llm/output-tokens --> `--output-tokens` | `1024` в релизе `0.2.0` | Резерв токенов на ответ. Значение положительное и меньше размера контекста. |
| <!-- docs-id: settings/processing/llm/timeout --> `--timeout` | `1740` с | Время обработки запроса к Ollama. Таймауты processor и Sync должны учитывать время генерации и очистки GPU. |
| <!-- docs-id: settings/processing/llm/gpu --> `--gpu-device`, `--gpu-mode` | `0`, `shared` | Карта и режим её использования. Для выделенной карты задайте `dedicated` явно. |
| <!-- docs-id: settings/processing/llm/gpu-directory --> `--gpu-directory` | `~/.local/share/pts-gpu0` | Абсолютный путь общей GPU при `shared`. |
| <!-- docs-id: settings/processing/llm/init-gpu-state --> `--init-gpu-state` | Выключен | Первичная инициализация пустого каталога. |
| <!-- docs-id: settings/processing/llm/api-key --> `PTS_LLM_KEY` | Сохранённое значение или случайный ключ | Ключ processor → LLM gateway. Можно задать скрытым вводом или через окружение. |
| <!-- docs-id: settings/processing/llm/configure --> `--output`, `--non-interactive` | Папка скрипта, выключен | Папка самостоятельного комплекта и режим передачи параметров аргументами. |
| <!-- docs-id: settings/processing/llm/upgrade-recovery --> `--upgrade-recovery` | Выключен | Обновляет запуск Ollama и механизм восстановления в уже настроенном комплекте с сохранением параметров. |

После релиза `0.2.0` конфигуратор исходников увеличил начальные значения контекста и резерва до `16384` и `4096` и стал сохранять ранее заданные значения. При повторной настройке релиза `0.2.0` сверяйте оба числа. Для длинных записей увеличивайте контекст и резерв с учётом GPU.

При пустом томе моделей Ollama требуется явный `ollama pull`. Наличие ответа `/health` означает, что API запустился. До загрузки выбранной модели обработка может возвращать `MODEL_NOT_READY`.

<!-- docs-id: settings/processing/gpu -->
### Использование GPU

| Режим | Подходит для | Параметры |
| --- | --- | --- |
| <!-- docs-id: settings/processing/gpu/dedicated --> `dedicated` | Отдельная GPU для каждого обработчика, в том числе на разных машинах. | Общий каталог не нужен. Режим Sync позволяет этапам работать одновременно. |
| <!-- docs-id: settings/processing/gpu/shared --> `shared` | Одна физическая GPU для Whisper и Ollama. | `--gpu-state-dir` у Whisper и `--gpu-directory` у LLM указывают на один абсолютный каталог того же хоста. GPU ID, UID и GID совпадают. Sync также использует `shared`. |

`--init-gpu-state` создаёт начальное состояние в пустом каталоге до запуска обработчиков. Он не сбрасывает существующее состояние и не восстанавливает частично удалённые файлы. Состояние `recovery` удерживает GPU до подтверждения освобождения. [Как настроить общую GPU](#/docs/server/shared-gpu).

<!-- docs-id: settings/processing/processor -->
### Processor

Sync Server добавляет processor при заданном `--llm-url`. Processor принимает расшифровку и использует каталог типов и промпты PTS. Порт processor доступен только в сети Compose.

| Параметр в `processor.env` | Источник и назначение |
| --- | --- |
| <!-- docs-id: settings/processing/processor/api-key --> `PTS_PROCESSOR_KEY` | Внутренний ключ Sync → processor. Создаётся и сохраняется автоматически. |
| <!-- docs-id: settings/processing/processor/gateway-url --> `PTS_LLM_GATEWAY_URL` | Адрес из `--llm-url`. |
| <!-- docs-id: settings/processing/processor/gateway-key --> `PTS_LLM_GATEWAY_KEY` | Ключ LLM gateway, полученный при настройке Sync. |
| <!-- docs-id: settings/processing/processor/gateway-ca --> `PTS_LLM_GATEWAY_CA_FILE` | Путь к публичному CA gateway внутри контейнера. Пустое значение использует системные CA. |
| <!-- docs-id: settings/processing/processor/allow-http --> `PTS_LLM_GATEWAY_ALLOW_HTTP` | Разрешение HTTP из `--allow-processing-http`. По умолчанию выключено. |
| <!-- docs-id: settings/processing/processor/timeout --> `PTS_PROCESSOR_TIMEOUT_SECONDS` | Таймаут на 30 секунд меньше таймаута Sync, максимум 1770 секунд. |

Промпты и пользовательские типы записей синхронизируются из Desktop. Они применяются к следующим попыткам обработки. Уже выгруженные заметки остаются прежними.
