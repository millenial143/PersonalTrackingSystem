# Personal Tracking System

Personal Tracking System хранит задачи в локальной базе SQLite на Linux. Разверните сервер на своём оборудовании, чтобы подключить Android для голосовых записей и синхронизировать данные.

[Скачать из релизов](https://github.com/millenial143/PersonalTrackingSystem/releases) · [Посмотреть демо](https://millenial143.github.io/PersonalTrackingSystem/) · [Открыть документацию](https://millenial143.github.io/PersonalTrackingSystem/#/docs)

![Окно Personal Tracking System с открытой карточкой задачи](docs/images/desktop.png)

## Что умеет PTS

- **Локальная база и свой сервер.** Desktop работает без сети. Свяжите задачи с папками проектов или храните их в «Личном». Для обмена между устройствами [разверните Sync Server](https://millenial143.github.io/PersonalTrackingSystem/#/docs/server/sync).
- **Голосовые задачи на Android.** Выберите пространство и надиктуйте задачу. Без сети Android сохранит запись на телефоне. После отправки и обработки на сервере появится карточка задачи. [Голосовые записи](https://millenial143.github.io/PersonalTrackingSystem/#/docs/usage/voice)
- **Дневник в Obsidian.** Сервер превращает расшифровку голосовой записи в заметку Markdown с заголовком и темами. Правила обработки задаются промптами для каждого типа записи. [Подключение Obsidian](https://millenial143.github.io/PersonalTrackingSystem/#/docs/usage/obsidian) · [Настройка промптов](https://millenial143.github.io/PersonalTrackingSystem/#/docs/usage/prompts)
- **Агенты через MCP.** Выберите проекты, в которых агент может читать или менять задачи. В настольном релизе `AGENTS.md` формируется из текстового шаблона, а в ветке разработки его можно собрать из модулей. [Подключение агента](https://millenial143.github.io/PersonalTrackingSystem/#/docs/usage/agents)

## С чего начать

1. Скачайте AppImage для Linux x86_64 и [создайте первую задачу на Desktop](https://millenial143.github.io/PersonalTrackingSystem/#/docs/desktop).
2. Для синхронизации установите [серверные компоненты из релизов](https://millenial143.github.io/PersonalTrackingSystem/#/docs/server). Начните с Sync Server. Для обработки голосовых записей подключите Whisper и Ollama.
3. Установите APK из релиза и [подключите Android](https://millenial143.github.io/PersonalTrackingSystem/#/docs/android).

## Для разработчиков

| Каталог | Содержимое |
| --- | --- |
| [`apps/desktop/`](apps/desktop/) | Настольный клиент на Tauri и React, локальная служба на Rust. |
| [`apps/mobile/`](apps/mobile/) | Android-клиент. |
| [`services/`](services/) | Комплекты Sync Server, Whisper, LLM Server и Dozzle. |
| [`site/`](site/) и [`docs/`](docs/) | Лендинг и исходники пользовательской документации. |
| [`tests/`](tests/) и [`specs/`](specs/) | Проверки и внутренние спецификации. |

### Запуск из исходников

Подготовьте Linux x86_64 и [системные зависимости Tauri](https://v2.tauri.app/start/prerequisites/). Версии инструментов указаны в [`apps/desktop/.node-version`](apps/desktop/.node-version), [`apps/desktop/package.json`](apps/desktop/package.json) и [`apps/desktop/rust-toolchain.toml`](apps/desktop/rust-toolchain.toml). Выполните из корня репозитория:

```sh
npm --prefix apps/desktop ci
./dev.sh
```

Команда `./dev.sh` использует отдельное хранилище для разработки. Для быстрой проверки запустите `./check.sh --quick`, для сборки AppImage выполните `./build.sh`. [Проверки компонентов](tests/README.md) · [Спецификация](specs/SPECIFICATION.md) · [Сборка сайта](specs/DOCUMENTATION.md)
