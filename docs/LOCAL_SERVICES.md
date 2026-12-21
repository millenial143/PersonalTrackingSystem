# Все сервисы на одном компьютере

Сервисы остаются отдельными Compose-проектами в `services/whisper`, `services/llm-server`, `services/sync-server` и `services/dozzle`. Настройка выполняется существующими `configure.py`; запуск и обновление — `docker compose up -d --build` из соответствующей папки. Нужны Docker Compose 2.30+, Python 3.10+ и настроенный NVIDIA Container Toolkit для GPU.

Порядок первого запуска:

1. Настроить Whisper и LLM, используя один каталог GPU-состояния в режиме `shared`. Запустить оба проекта. Для существующей установки сохранить имена Compose-проектов и тома моделей.
2. Экспортировать публичный CA каждого обработчика из его контейнера Caddy. Передать эти CA, HTTPS-адреса и соответствующие ключи конфигуратору sync. Адрес должен быть доступен из контейнера: `127.0.0.1` внутри sync означает сам sync, а не компьютер.
3. Запустить sync вместе с внутренним processor. Экспортировать публичный CA sync и выпустить отдельные ключи desktop и mobile.
4. Настроить Dozzle в подходящей роли по его README и запустить его Compose-проект. Уже работающую установку не менять без необходимости.

Адреса, порты и фактическое состояние конкретного запуска фиксируются в локальной папке `client-access/`. Примеры и параметры: [sync](../services/sync-server/README.md), [Whisper](../services/whisper/README.md), [LLM](../services/llm-server/README.md), [Dozzle](../services/dozzle/README.md).

## Локальный Dozzle

В текущем локальном развёртывании `services/dozzle` сохранён в роли агента. Веб-интерфейс Dozzle настроен отдельным Compose-проектом в `client-access/deploy/dozzle-server/`. Запуск из корня репозитория:

```bash
docker compose --project-directory client-access/deploy/dozzle-server up -d
```

Эта папка, её конфигурация и резервные копии исключены из Git вместе со всем `client-access/`. Инструкция в `docs/` остаётся частью репозитория.

## Файлы доступа для клиентов

Папка `client-access/` в корне репозитория исключена из Git целиком. Она предназначена для локальных файлов подключения:

- отдельные JSON-файлы ключей desktop и mobile, выпущенных sync;
- публичные CA sync, Whisper и LLM;
- ключи доступа к обработчикам, если они нужны для настройки или диагностики;
- локальная памятка с адресами и назначением файлов.

Desktop и Android используют адрес sync, его публичный CA и свой ключ устройства. Ключи Whisper/LLM нужны серверу синхронизации, а не мобильному приложению. Не передавайте клиентам приватные ключи CA, внутренний ключ processor или ключ управления Ollama.

Экспорт CA выполняется из папки соответствующего сервиса:

```bash
docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt > ../../client-access/SERVICE-ca.crt
```

Вместо `SERVICE` укажите `sync`, `whisper` или `llm`. Выпуск ключей выполняется из `services/sync-server`:

```bash
umask 077
docker compose exec -T sync pts-sync-server key desktop desktop-local > ../../client-access/desktop-key.json
docker compose exec -T sync pts-sync-server key mobile android-local > ../../client-access/mobile-key.json
```

Не перезаписывайте имеющиеся файлы ключей при обычном перезапуске: новый выпуск создаёт дополнительный ключ, а прежний продолжает действовать до отзыва. Не публикуйте содержимое папки или сгенерированные `runtime.env`, `processor.env`, Compose-конфиги с секретами. Проверка исключения: `git check-ignore client-access/desktop-key.json`.

Для обновления исходников пересоберите соответствующий Compose-проект. Не используйте `down -v`: постоянные тома содержат базу, записи, модели и сертификаты. Запущенный контейнер и успешная проверка health не заменяют проверку создания задачи и дневниковой записи с клиента.
