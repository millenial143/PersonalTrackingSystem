<!-- docs-id: server -->
## Разверните серверные сервисы

Сначала подключите Desktop к Sync Server. Затем добавьте распознавание речи и обработку текста. Dozzle можно подключить отдельно для просмотра журналов.

На машине Sync нужны Python 3.10+, Docker Engine и Docker Compose 2.30+. На машинах моделей также нужны драйвер NVIDIA и NVIDIA Container Toolkit. Проверьте у пользователя, который будет запускать сервисы, что `docker info` и `docker compose version` выполняются без ошибки.

Скачайте ZIP нужного компонента из **Assets**. Распакуйте каждый комплект в отдельную папку. Все команды для компонента выполняйте в его распакованной папке.

| Компонент | Архив |
| --- | --- |
| [Sync Server 0.2.0](https://github.com/millenial143/PersonalTrackingSystem/releases/tag/sync-server-v0.2.0) | `pts-sync-server-0.2.0.zip` |
| [Whisper 0.1.1](https://github.com/millenial143/PersonalTrackingSystem/releases/tag/whisper-v0.1.1) | `pts-whisper-0.1.1.zip` |
| [LLM Server 0.2.0](https://github.com/millenial143/PersonalTrackingSystem/releases/tag/llm-server-v0.2.0) | `pts-llm-server-0.2.0.zip` |
| [Dozzle 0.1.0](https://github.com/millenial143/PersonalTrackingSystem/releases/tag/dozzle-v0.1.0) | `pts-dozzle-0.1.0.zip` |

В примерах Sync работает на `192.168.1.50`, модели на `192.168.1.51`, а все устройства находятся в одной локальной сети. Замените IP адресами своих машин. На одной машине укажите один IP для всех сервисов и сохраните разные порты.

<!-- docs-id: server/sync -->
### Поднимите Sync Server и подключите Desktop

1. Распакуйте комплект `pts-sync-server-<версия>.zip`.
2. Выполните `python3 configure.py`. Введите IP сервера `192.168.1.50`, входящий интерфейс `0.0.0.0`, HTTPS-порт `18000` и TLS `internal`. Оставьте URL Whisper и LLM пустыми. Подробности есть в [настройках Sync Server](#/docs/settings/sync).
3. Запустите сервисы и убедитесь, что Compose показывает контейнеры `sync` и `caddy`.

```sh
docker compose config --quiet
docker compose up -d --build
docker compose ps
```

<!-- docs-id: server/caddy -->
#### Экспортируйте CA и выдайте ключ Desktop

Caddy принимает HTTPS-запросы к Sync Server. В режиме `internal` Caddy выдаёт сертификат со своим корневым CA. Клиенту нужен публичный сертификат этого CA.

```sh
docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt > sync-ca.crt
```

Скопируйте `sync-ca.crt` на ПК. Если нужен публичный сертификат для домена, используйте [режим public](#/docs/settings/sync/tls) и следуйте требованиям к DNS и портам.

Выпустите ключ для ПК. Эти команды запишут ответ в приватный файл.

```sh
umask 077
docker compose exec -T sync pts-sync-server key desktop desktop-pc > desktop-key.json
```

Откройте [настройки синхронизации Desktop](#/docs/settings/desktop/sync). Укажите `https://192.168.1.50:18000`, значение поля `key` из `desktop-key.json` и публичный [сертификат CA](#/docs/settings/sync/ca-certificate). Проверьте подключение и запустите синхронизацию базы. Сначала подключайте Desktop. При первой синхронизации сервер принимает UUID его базы и список проектов.

<!-- docs-id: server/whisper -->
### Добавьте Whisper для расшифровки

1. Распакуйте `pts-whisper-<версия>.zip` на машине с NVIDIA GPU.
2. Выполните `python3 configure.py`. Укажите адрес машины `192.168.1.51`, bind `0.0.0.0`, порт `18001` и TLS `internal`. Для начала выберите движок `openai` и модель `medium`. Выберите `dedicated`, если эта GPU выделена Whisper. Для одной GPU с Ollama используйте [Shared GPU](#/docs/server/shared-gpu).
3. Запустите контейнеры. Скопируйте публичный CA на машину Sync Server и сохраните значение `PTS_ASR_KEY` из `runtime.env` для настройки Sync.

```sh
docker compose up -d --build
docker compose ps
docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt > whisper-ca.crt
```

При первом распознавании Whisper загружает модель. Состояние контейнера подтверждает запуск сервиса. Расшифровка пробной записи подтверждает, что модель работает. См. [настройки Whisper](#/docs/settings/processing/whisper).

<!-- docs-id: server/llm -->
### Добавьте Ollama для обработки текста

1. Распакуйте `pts-llm-server-<версия>.zip` на машине модели.
2. Выполните `python3 configure.py`. Укажите сетевой IP, bind `0.0.0.0`, порт `18002` и TLS `internal`. Выберите модель и укажите GPU. Если карта отдельная, явно задайте `dedicated`. Если карта общая, используйте [Shared GPU](#/docs/server/shared-gpu).
3. Запустите контейнеры. Скачайте выбранную модель, если используете пустой том Ollama. В примере выбрана модель `phi4`. Оставьте достаточно видеопамяти для вашей модели и контекста.

```sh
docker compose up -d --build
docker compose exec ollama ollama pull phi4
docker compose exec ollama ollama list
docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt > llm-ca.crt
```

Проверьте, что `ollama list` показывает модель, выбранную при настройке. Передайте публичный `llm-ca.crt` на машину Sync Server. Сохраните значение `PTS_LLM_KEY` из `runtime.env`. Для существующего каталога моделей следуйте [настройкам LLM gateway](#/docs/settings/processing/llm).

<!-- docs-id: server/processor -->
### Подключите обработчики к Sync Server

1. В папке Sync Server повторно выполните `python3 configure.py`. Сохраните имя Compose-проекта, IP, порт и режим TLS.
2. Для Whisper укажите `https://192.168.1.51:18001`, путь к `whisper-ca.crt` и ключ Whisper. Для LLM gateway укажите его HTTPS-адрес, например `https://192.168.1.51:18002`, путь к `llm-ca.crt` и ключ gateway. Введите только адреса сервисов без пути API. Если настроен публичный TLS, оставьте поле CA соответствующего сервиса пустым.
3. Подтвердите перезапись конфигурации буквой `y`, когда конфигуратор это запросит. Примените настройки.

```sh
docker compose up -d --build --force-recreate
docker compose ps
docker compose logs --tail=100 sync processor
```

При заданном LLM URL конфигуратор добавляет `processor` в стек Sync. Он передаёт текст в LLM gateway и проверяет результат обработки задачи или заметки. Если подключён только Whisper, сервер сохраняет расшифровку со статусом `transcribed`. После [подключения Android](#/docs/android/connect) отправьте пробную запись и проверьте, что она дошла до готовой задачи или заметки. [Настройки подключения обработчиков](#/docs/settings/sync/processing).

<!-- docs-id: server/shared-gpu -->
### Используйте одну GPU для Whisper и Ollama

На одной физической GPU запустите Whisper и Ollama на одном хосте. Выберите `shared` в конфигураторах обоих сервисов и в конфигураторе Sync Server. Укажите один GPU ID и один локальный абсолютный каталог, например `/srv/pts/gpu0`. Оба обработчика должны использовать одинаковые UID и GID при работе с каталогом.

До запуска обоих обработчиков инициализируйте пустой каталог один раз. В интерактивном конфигураторе подтвердите создание состояния. При настройке второго сервиса укажите этот же каталог. Не удаляйте файлы состояния, пока сервисы используют карту. Остановите отдельную хостовую Ollama на этой GPU до запуска контейнеров.

В режиме `shared` Sync отправляет конечный пакет записей в Whisper, затем пакет расшифровок в LLM. Whisper и Ollama освобождают видеопамять перед передачей карты другому сервису. Если у сервисов отдельные карты, в том числе на разных машинах, выберите `dedicated` во всех трёх конфигураторах. Этапы тогда могут работать одновременно. [Параметры GPU](#/docs/settings/processing/gpu).

<!-- docs-id: server/dozzle -->
### Подключите Dozzle для просмотра журналов

1. Распакуйте `pts-dozzle-<версия>.zip` на машине Sync. Нужны Python 3.9+, Docker Compose v2 и OpenSSL с Ed25519.
2. Выполните `python3 configure.py server`. Укажите доступный браузеру IP, HTTPS-порт `18003`, TLS `internal` и доступ к локальному Docker. Для просмотра выберите `actions=n`. Задайте логин и пароль.
3. Запустите контейнеры. Для внутреннего TLS добавьте экспортированный публичный CA в хранилище доверия браузера или системы. Откройте `https://192.168.1.50:18003` и войдите.

```sh
docker compose -f compose.yaml config --quiet
docker compose -f compose.yaml up -d
docker compose -f compose.yaml cp caddy:/data/caddy/pki/authorities/local/root.crt ./dozzle-web-ca.crt
```

Для просмотра контейнеров с другой машины распакуйте на ней отдельную чистую копию комплекта. Передайте пару `certs/dozzle_cert.pem` и `certs/dozzle_key.pem` с центрального сервера по защищённому каналу. Выполните `python3 configure.py agent`, укажите эту пару, сетевой bind и порт `17007`. Запустите агент командой `docker compose -f compose.yaml up -d`. Затем повторите настройку центрального сервера. Добавьте адрес агента, например `192.168.1.51:17007`, и примените конфигурацию. Откройте порт агента только для центрального сервера.

В Dozzle выберите контейнер. Для просмотра пути одной записи объедините журналы нескольких контейнеров и найдите UUID записи. Старые строки, записанные без UUID, сопоставляйте по времени и этапу. [Настройки Dozzle](#/docs/settings/dozzle).
