<!-- docs-id: overview -->
## Как устроен PTS

Personal Tracking System хранит задачи в локальной базе на компьютере. Desktop можно использовать без сервера. Если нужен обмен с Android, разверните Sync Server на своём сервере.

| Компонент | Что делает |
| --- | --- |
| [Desktop](#/docs/desktop) | Хранит локальную базу, показывает задачи и настройки, даёт агентам доступ через MCP. |
| [Sync Server](#/docs/server/sync) | Обменивается данными с Desktop и Android, принимает голосовые записи и ведёт очередь обработки. |
| [Whisper](#/docs/server/whisper) | Превращает аудио в текст. |
| [Processor и Ollama](#/docs/server/processor) | Применяют промпты к расшифровке и превращают её в задачу или заметку для Obsidian. |
| [Android](#/docs/android) | Отправляет голосовые записи на Sync Server, когда доступна сеть. |
| [Dozzle](#/docs/server/dozzle) | Показывает журналы контейнеров в браузере. |

Начните с [установки Desktop](#/docs/desktop) и создайте первую задачу. Затем [разверните сервер](#/docs/server) и [подключите Android](#/docs/android). Установочные файлы и серверные комплекты находятся в [релизах PTS](https://github.com/millenial143/PersonalTrackingSystem/releases).

Чтобы настроить уже работающую систему, откройте [справочник настроек](#/docs/settings). Для обновления, резервного копирования и поиска ошибок откройте [обслуживание](#/docs/maintenance).
