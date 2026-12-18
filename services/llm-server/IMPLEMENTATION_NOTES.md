# Проверяемые границы интеграции

## Контекст

Адаптер предназначен для официального Ollama `phi4` Q4_K_M: architecture phi3,
context 16384, tokenizer gpt2 с pre-tokenizer dbrx. Проверяются manifest digest,
SHA-256 шаблона, отсутствие добавочного system prompt и метаданные tokenizer.
Другой digest/шаблон не считается автоматически совместимым.

Проверенный manifest SHA-256:
`ac896e5b8b34a1f4efa7b14d7520725140d5512484457fab45d2a4ea14c69dba`.
Template SHA-256:
`32695b892af87ef8fca6e13a1a31c67c1441d7398be037e366e2fc763857c06a`.
Manifest получен из официального registry без скачивания весов.

Для всех переданных сообщений (system/user/assistant) фиксированный шаблон добавляет роли,
разделители и assistant prefix. Считаются UTF-8 bytes **всего** отрендеренного
ввода, schema JSON и два дополнительных токена. Это верхняя граница, не точное
число токенов. Byte-level BPE начинает с единиц исходных байтов, merges уменьшают
их число; DBRX splitting не добавляет содержимое. Специальные токены считаются
их длинными текстовыми написаниями, что дополнительно завышает оценку.
Резерв генерации входит в num_ctx. API отклоняет текст до загрузки модели,
если граница не помещается. Пользовательский текст и prompt не усекаются.

Ollama 0.13.5 поддерживает `truncate:false` и `shift:false`; httpx явно отправляет
оба поля вместе с сообщениями, техническими options и необязательной JSON Schema.
`done_reason` stop/length возвращается вызывающему processor; отсутствие терминального
события или неизвестная причина — ошибка протокола. Шлюз не содержит промптов,
LangChain и прикладных схем; raw content не разбирается как JSON бизнес-объекта.

Первичные источники:

- [Phi4 artifact metadata](https://ollama.com/library/phi4:latest/blobs/fd7b6731c33c)
- [Phi4 chat template](https://ollama.com/library/phi4:latest/blobs/32695b892af8)
- [Pinned Ollama tokenizer implementation](https://github.com/ollama/ollama/blob/v0.13.5/llama/llama.cpp/src/llama-vocab.cpp)
- [Pinned prompt/context handling](https://github.com/ollama/ollama/blob/v0.13.5/server/prompt.go)
- [Pinned HTTP handlers](https://github.com/ollama/ollama/blob/v0.13.5/server/routes.go)

## Отмена

Внешний HTTP не streaming. Внутри используется асинхронный httpx поток
с отдельным клиентом на генерацию. При отмене закрываются response stream
и весь принадлежащий генерации transport. Генерация не исполняется в detached thread.
После закрытия соединения API отправляет `keep_alive:0` для настроенной модели
и всех runners выделенной Ollama, затем требует валидный пустой `/api/ps`.
Исходник закреплённой Ollama передаёт HTTP request context в scheduler/completion.
Неподтверждённая очистка сохраняет recovery-маркер.

HTTP boundary использует чистый ASGI: ограниченное тело воспроизводится один раз,
затем `receive` передаётся без посредника, чтобы disconnect processor дошёл до
обработчика. После отмены генерации её завершение ожидается под `asyncio.shield`:
повторная отмена родительского запроса не прерывает подтверждённую выгрузку GPU.

При внезапной смерти самого API закрытие старого запроса нельзя подтвердить одним
пустым `/api/ps`. Для автоматического восстановления supervisor внутри контейнера
Ollama завершает прежний процесс и его потомков, запускает новый и подтверждает
готовность. API сохраняет GPU-маркер до этого подтверждения, отдельной проверки
пустого `/api/ps` и сверки generation. Сбой оставляет recovery; watchdog повторяет
попытку через минуту. Старые конфигурации без supervisor требуют ручного способа.

Проверки transport с искусственным HTTP-сервером доказывают закрытие соединения
и порядок вызовов клиента. Они не доказывают физическое освобождение VRAM:
это отдельная приёмка закреплённого Ollama/драйвера на GPU.
