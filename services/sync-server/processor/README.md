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

TLS проверяет имя сервера и доверие сертификату. Дополнительный CA применяется только к клиенту gateway; HTTPS-проверка не отключается. HTTP redirects и переменные proxy окружения не используются. LangChain tracing отключён, в том числе если переменные окружения включают LangSmith tracing. Ключи, входные промпты и успешные результаты не логируются; по запросу пользователя отклонённый вывод модели при `INVALID_MODEL_OUTPUT` сохраняется для диагностики.

Промпты можно монтировать как `./processor/prompts:/app/prompts:ro`; процесс работает под UID/GID `65532:65532` и должен иметь право их читать. Пакетные файлы перечитываются после пересоздания processor. Настройки из desktop передаются sync в каждом запросе и применяются без пересборки. Контейнер содержит исходники и точный `requirements.lock`; для сборки не нужны другие исходники вне папки processor.

## Контракт и поведение

`POST /v2/process`, `Authorization: Bearer <PTS_PROCESSOR_KEY>`, `Content-Type: application/json`:

```json
{"mode":"task","recording_id":"00000000-0000-0000-0000-000000000001","request_id":"00000000-0000-0000-0000-000000000002","text":"Не удалять 12 файлов. Проверить отчёт."}
```

Ответ processor: `mode`, `title`, `description`, `model`, `prompt_version`, `mock:false`. Одна запись создаёт одну задачу. Название — до 300 символов без переносов, описание — непустой обычный текст до 64 КиБ UTF-8. Промпт требует сохранять смысл, отрицания, числа, имена и ограничения, исправлять орфографию и структурировать текст без выдуманных шагов или сроков. Эти требования к смыслу нуждаются в отдельной приёмке на настоящей модели; формальная JSON-валидация не доказывает качество перефразирования.

Режим `diary` выполняет два вызова fidelity_v3: редактуру и JSON с названием и темами; подробности ниже. Результат с `done_reason:length`, лишними полями, неверными типами, повторными JSON-ключами или превышенными лимитами отклоняется. Текст не обрезается и не дополняется автоматически. Общий предел HTTP-тела — 512 КиБ; сообщения system+user вместе — до 64 КиБ UTF-8. Фактическое окно модели проверяет gateway, который может вернуть `CONTEXT_LIMIT` раньше этого предела.

Исходящий запрос — только `POST /v1/generate`: отдельный UUID каждого дневникового этапа/попытки, сообщения и `options.temperature=0`. JSON Schema передаётся для задач и для второго этапа fidelity_v3. Модель и значения context/output остаются настройками gateway; processor не подменяет их.

При deadline или отключении sync processor отменяет цепочку и закрывает фактическое HTTP-соединение с gateway. Gateway после отключения клиента останавливает свой запрос к Ollama и подтверждает выгрузку по собственному протоколу. Processor не объявляет GPU свободной и не обращается к Docker/Ollama напрямую. Обычная последовательность бюджетов: gateway `1740` секунд, processor `1770`, sync `1800`; соединение с gateway устанавливается не дольше 10 секунд.

Для дневника невалидный ответ модели повторяет только текущий этап до трёх раз. Ранее успешно завершённые этапы внутри этого вызова сохраняются. После исчерпания попыток возвращается временная `INVALID_MODEL_OUTPUT`; sync ставит запись в конец очереди с задержкой и без ограничения числа циклов. Транспортные ошибки и ошибки конфигурации не расходуют локальные попытки: их обрабатывает очередь sync. Для задач локальные повторы не добавлены. Безопасные известные коды ошибок gateway сохраняются, посторонние сообщения/ответы не раскрываются. Ошибки авторизации 401/403 остаются постоянными, malformed request/лимиты также не становятся бесконечными временными повторами. Логи содержат request/recording ID, начало/завершение цепочки и исходящего запроса, код ошибки и длительность.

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

The default diary pipeline uses two sequential calls through the existing LLM
gateway. First, a single user message uses `prompts/fidelity-correct.txt` to edit
the transcript as plain text. Then `prompts/fidelity-metadata.txt` uses that
correction and the newline-separated theme catalogue to request `title` and
`themes` under a JSON Schema. Each call receives the selected category.
A missing catalogue gives the model an empty list of suggestions.

Optional `prompts` are a complete per-request snapshot. Tasks accept `{task}`.
Diary requests accept `{correct, metadata}` for fidelity_v3 or the existing
`{correct, themes, title}` for Actuarius-style processing. The latter runs
three plain-text calls and parses themes from `<theme>…</theme>` tags. It uses
the original theme separator and includes `#### Type: #<selected type>` in
the title stage. Incomplete or mixed prompt sets, empty prompts, and diary
templates without the literal `{text}` are rejected.

The version hash covers all active templates. Gateway settings still select
the model, context and output budget. The service result is
`{mode,title,text,themes,model,prompt_version,mock:false}`. Oversized requests
fail without clipping the transcript. The processor may remove auxiliary
theme suggestions from the end of the catalogue to fit the message budget.

Each invalid diary stage output gets up to three attempts with distinct gateway
request UUIDs. Retries affect only that stage; a truncated `done_reason:length`
also counts as invalid output. Exhaustion returns retryable `INVALID_MODEL_OUTPUT`
to the durable sync queue. The request-wide deadline still bounds all attempts.
Cancellation closes the current gateway response and HTTP pool.

Logs include recording correlation, stage attempt counters, rejection and exhaustion.
The stage is `diary_correct` or `diary_metadata` for fidelity_v3. Actuarius-style
requests also use `diary_themes` and `diary_title`.
On `INVALID_MODEL_OUTPUT`, rejected content is logged as `model_output` with
`reason`, `stage`, attempt and correlation IDs. The UTF-8 prefix is limited to
64 KiB, with full observed byte count and an explicit truncation flag. An upstream
rejection without content uses `output_available=false` and `model_output=null`;
inspect gateway logs for that request. Successful output, input prompts and keys
remain excluded. The rejected output can contain private diary text. Syntax checks do not prove
that the model preserved the meaning of the recording.

Для длинных дневников учитывайте резерв ответа gateway (`PTS_LLM_OUTPUT_TOKENS`): исправленный текст должен целиком поместиться в ответ и вместе с входом — в контекст модели. При необходимости увеличьте существующие параметры gateway в его конфигурации. Ответ, оборванный по лимиту, не публикуется; исходная расшифровка сохраняется, после исправления лимитов используйте retry. Разбиение длинных записей на части в эту версию не входит.
