# Обработка расшифровок для sync-server

Внутренний Python/FastAPI-сервис из самостоятельной папки `services/sync-server`. База, записи MP3, исходные расшифровки, очередь и повторы остаются у sync. Processor получает текст, выполняет бизнес-цепочку и возвращает результат; своих постоянных данных и доступа к GPU у него нет.

Цепочка LangChain: `ChatPromptTemplate` → асинхронный HTTP-вызов model gateway через `RunnableLambda` → строгая проверка результата. Пакетные промпты находятся в `prompts/`; SHA256 фактически применённых промптов возвращается как `prompt_version`. В gateway нет требований к задаче или дневнику: он отвечает за модель, контекст, GPU и выгрузку Ollama.

## Запуск и конфигурация

Используйте `configure.py` в родительской папке sync-server ; processor — единственная схема обработки. Родительский Compose собирает `./processor`, публиковать его порт наружу не нужно. Сервис слушает `8000` внутри сети Compose, `/health` возвращает `{"status":"ok"}` без обращения к модели. Файл `processor.env` содержит отдельный внутренний ключ и настройки gateway:

| Переменная | Назначение |
|---|---|
| `PTS_PROCESSOR_KEY` | Bearer-ключ для запросов sync → processor |
| `PTS_LLM_GATEWAY_URL` | Origin gateway: `https://адрес:порт`, без пути, query и credentials |
| `PTS_LLM_GATEWAY_KEY` | Отдельный Bearer-ключ gateway |
| `PTS_LLM_GATEWAY_CA_FILE` | Дополнительный публичный CA gateway, например `/config/llm-ca.pem`; пусто для системного доверия |
| `PTS_LLM_GATEWAY_ALLOW_HTTP` | `false` по умолчанию; HTTP требует явного `true`, в том числе для loopback |
| `PTS_PROCESSOR_TIMEOUT_SECONDS` | Общий срок цепочки, по умолчанию `1770` секунд |

TLS проверяет имя сервера и доверие сертификату. Дополнительный CA применяется только к клиенту gateway; HTTPS-проверка не отключается. HTTP redirects и переменные proxy окружения не используются. LangChain tracing отключён, в том числе если переменные окружения включают LangSmith tracing. Ключи и тексты не логируются.

Промпты можно монтировать как `./processor/prompts:/app/prompts:ro`; процесс работает под UID/GID `65532:65532` и должен иметь право их читать. Пакетные файлы перечитываются после пересоздания processor. Настройки из desktop передаются sync в каждом запросе и применяются без пересборки. Контейнер содержит исходники и точный `requirements.lock`; для сборки не нужны другие исходники вне папки processor.

## Контракт и поведение

`POST /v2/process`, `Authorization: Bearer <PTS_PROCESSOR_KEY>`, `Content-Type: application/json`:

```json
{"mode":"task","recording_id":"00000000-0000-0000-0000-000000000001","request_id":"00000000-0000-0000-0000-000000000002","text":"Не удалять 12 файлов. Проверить отчёт."}
```

Ответ processor: `mode`, `title`, `description`, `model`, `prompt_version`, `mock:false`. Одна запись создаёт одну задачу. Название — до 300 символов без переносов, описание — непустой обычный текст до 64 КиБ UTF-8. Промпт требует сохранять смысл, отрицания, числа, имена и ограничения, исправлять орфографию и структурировать текст без выдуманных шагов или сроков. Эти требования к смыслу нуждаются в отдельной приёмке на настоящей модели; формальная JSON-валидация не доказывает качество перефразирования.

Режим `diary` выполняет коррекцию текста, затем получает название и темы одним JSON-запросом; подробности ниже. Результат с `done_reason:length`, лишними полями, неверными типами, повторными JSON-ключами или превышенными лимитами отклоняется. Текст не обрезается и не дополняется автоматически. Общий предел HTTP-тела — 512 КиБ; сообщения system+user вместе — до 64 КиБ UTF-8. Фактическое окно модели проверяет gateway, который может вернуть `CONTEXT_LIMIT` раньше этого предела.

Исходящий запрос — только `POST /v1/generate`: UUID запроса, сообщения system/user, JSON Schema результата, `options.temperature=0`. Модель и значения context/output остаются настройками gateway; processor не подменяет их.

При deadline или отключении sync processor отменяет цепочку и закрывает фактическое HTTP-соединение с gateway. Gateway после отключения клиента останавливает свой запрос к Ollama и подтверждает выгрузку по собственному протоколу. Processor не объявляет GPU свободной и не обращается к Docker/Ollama напрямую. Обычная последовательность бюджетов: gateway `1740` секунд, processor `1770`, sync `1800`; соединение с gateway устанавливается не дольше 10 секунд.

Автоматических повторов в processor нет — ими владеет sync. Безопасные известные коды ошибок gateway сохраняются, посторонние сообщения/ответы не раскрываются. Ошибки авторизации 401/403 остаются постоянными, malformed request/лимиты также не становятся бесконечными временными повторами. Логи содержат request/recording ID, начало/завершение цепочки и исходящего запроса, код ошибки и длительность.

## Изолированные проверки

Из корня репозитория в подготовленном Python-окружении:

```bash
.cache/llm-server-venv/bin/python -m pytest services/sync-server/processor/tests/test_processor.py -q
PTS_TEST_LOCAL_SOCKETS=1 .cache/llm-server-venv/bin/python -m pytest services/sync-server/processor/tests/test_socket_pipeline.py -q
```

Второй набор требует полный репозиторий с `services/llm-server`; в отдельной копии sync-server он пропускается с объяснением. Обычные unit-тесты работают в самостоятельной папке. Второй набор использует реальные loopback TCP-соединения processor → gateway → fake Ollama, без моделей, GPU и Docker. Он проверяет deadline и отключение клиента: закрытие соединения с Ollama, запрос выгрузки, затем освобождение маркера GPU. Проверка metadata модели подменена; проверка настоящего tokenizer/context остаётся в тестах gateway и реальной приёмке. Сетевой sandbox может требовать отдельного разрешения на эти локальные сокеты.

### Diary processing and prompt overrides

`GET /health` advertises `capabilities.diary=true`. `POST /v2/process` also
accepts `mode: "diary"`, an explicit stable `diary_type` slug, and optional
`known_themes: [string]`. The selected type is supplied by the recording client;
the processor never classifies it or extracts a date from filenames.

A diary request performs two sequential calls through the existing LLM gateway:
first correction (strict JSON `{text}`), then title/themes from that full
corrected text (strict JSON `{title,themes}`). It returns
`{mode,title,text,themes,model,prompt_version,mock:false}`. No transcript is
summarized or clipped to fit a context; oversized requests/results fail. The
existing gateway retains ownership of model, context checks, GPU and timeouts.
Cancellation closes the current gateway response and HTTP pool.

Optional `prompts` are a complete per-request snapshot: `{task: string}` for a
task, `{correct: string, metadata: string}` for a diary. Unknown/missing keys,
empty prompts and unsupported metadata are rejected. The version hash covers
the actual task prompt or both diary prompts. Without overrides, packaged
`prompts/task.txt`, `prompts/correct.txt` and `prompts/metadata.txt` apply. Diary
defaults adapt Actuarius `fix_note`, `indentify_themes` and `generate_name`
(`src/modules/agent.py`, blob `ab7d90434c915f6acd6d0709713bce2e8ae9f055`),
using strict JSON instead of XML and excluding its type/date inference.

Logs contain request/recording correlation and `task`, `diary_correct` or
`diary_metadata` stage labels; they exclude text, prompts, keys and model output.

Для длинных дневников учитывайте резерв ответа gateway (`PTS_LLM_OUTPUT_TOKENS`, по умолчанию 1024): исправленный текст должен целиком поместиться в ответ и вместе с входом — в контекст модели. При необходимости увеличьте существующие параметры gateway в его конфигурации. Ответ, оборванный по лимиту, не публикуется; исходная расшифровка сохраняется, после исправления лимитов используйте retry. Разбиение длинных записей на части в эту версию не входит.
