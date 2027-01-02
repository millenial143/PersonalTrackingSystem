<!-- docs-id: settings/dozzle -->
## Настройки Dozzle

`python3 configure.py server` задаёт настройки веб-интерфейса. `python3 configure.py agent` задаёт настройки удалённого агента. Имя Compose-проекта и роль сохраняются за папкой развёртывания. Для другой роли или имени используйте чистую копию комплекта. [Как подключить Dozzle](#/docs/server/dozzle).

<!-- docs-id: settings/dozzle/server -->
### Центральный сервер

| Поле | По умолчанию | Назначение |
| --- | --- | --- |
| <!-- docs-id: settings/dozzle/server/role --> Роль | `server` | Веб-интерфейс с локальными и удалёнными контейнерами. |
| <!-- docs-id: settings/dozzle/server/compose-project --> Имя Compose-проекта | `pts-dozzle` | Имя стека и постоянных томов. |
| <!-- docs-id: settings/dozzle/server/bind --> IP для публикации | `127.0.0.1` | Интерфейс для доступа к HTTPS. Укажите сетевой IP для доступа с другого устройства. |
| <!-- docs-id: settings/dozzle/server/address --> IP или DNS-имя HTTPS | `localhost` | Имя или IP в сертификате. Браузер использует тот же адрес. |
| <!-- docs-id: settings/dozzle/server/tls --> TLS | `internal` | Caddy выдаёт сертификат со своим CA. Для `public` нужны публичное DNS-имя и доступные порты для ACME. |
| <!-- docs-id: settings/dozzle/server/https-port --> Внешний HTTPS-порт | `18003` | Порт веб-интерфейса. |
| <!-- docs-id: settings/dozzle/server/http-port --> Внешний HTTP-порт | `80` | Используется в режиме `public` для получения сертификата. |
| <!-- docs-id: settings/dozzle/server/local-containers --> Местные Docker-контейнеры | `y` | Подключает локальный Docker socket. |
| <!-- docs-id: settings/dozzle/server/remote-agents --> Удалённые агенты | Пусто | Адреса в формате `host:port` через запятую. Ввод `-` очищает список. Требуется доступ к локальному Docker или хотя бы к одному агенту. |
| <!-- docs-id: settings/dozzle/server/username --> Логин | `admin` | Учётная запись встроенного входа Dozzle. |
| <!-- docs-id: settings/dozzle/server/password --> Пароль | Требуется при первом запуске | От 12 символов до 72 байт UTF-8. Настройщик хранит хеш в `users.yml`. При повторной настройке пароль сохраняется, пока его явно не заменят. |

<!-- docs-id: settings/dozzle/actions -->
### Действия над контейнерами

Поле **Разрешить actions?** имеет начальное значение `y`. Оно даёт права запускать, останавливать, перезапускать, удалять и обновлять контейнеры. Для просмотра журналов выберите `n` на сервере и каждом агенте, которому не нужны действия. Для действия над удалённым контейнером нужны разрешения на обоих концах. Shell и attach выключены.

<!-- docs-id: settings/dozzle/agent -->
### Удалённый агент

| Поле | По умолчанию | Назначение |
| --- | --- | --- |
| <!-- docs-id: settings/dozzle/agent/role --> Роль | Выбирается `agent` | Один агент на удалённый Docker-хост. |
| <!-- docs-id: settings/dozzle/agent/compose-project --> Имя Compose-проекта | `pts-dozzle-agent` | Имя стека на этой машине. |
| <!-- docs-id: settings/dozzle/agent/bind --> IP для публикации | `127.0.0.1` | Сетевой интерфейс, доступный центральному серверу. |
| <!-- docs-id: settings/dozzle/agent/tls-port --> Внешний TLS-порт агента | `17007` | Порт для соединения с центрального сервера. В контейнере агент слушает `7007`. |
| <!-- docs-id: settings/dozzle/agent/certificate --> Пути к сертификату и ключу | `certs/dozzle_cert.pem` и `certs/dozzle_key.pem` | Та же пара, которую использует центральный Dozzle. Сгенерированная пара действует 10 лет и не продлевается автоматически. |
| <!-- docs-id: settings/dozzle/agent/actions --> Actions | `y` | Локальное разрешение действий над контейнерами у этого агента. |

Публичный CA веб-интерфейса Caddy нужен браузеру. Сертификат и приватный ключ агента нужны для связи Dozzle между машинами. При смене пары она заменяется на сервере и всех агентах одновременно.
