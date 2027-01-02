# Dozzle deployment bundle 0.1.0

Первый самостоятельный ZIP комплекта развёртывания просмотра Docker-логов: конфигуратор server/agent, HTTPS Caddy, обязательный вход с bcrypt и собственная TLS-пара для связи с агентами. Shell отключён; включение actions разрешает операции шире остановки контейнера. Dozzle читает локальный Docker и подключается к отдельно установленным агентам.

Артефакт: `pts-dozzle-0.1.0.zip`. Версия комплекта PTS — 0.1.0; закреплённый upstream Dozzle — `amir20/dozzle:v11.6.2`. После распаковки: `python3 configure.py server` или `python3 configure.py agent`, затем `docker compose -f compose.yaml up -d`. Локальная Docker-сборка не требуется. Нужны Python 3.9+, Docker Compose v2 и OpenSSL с Ed25519; отсутствующие образы скачиваются из registry.

Проверки конфигуратора описаны в `specs/IMPLEMENTATION_STATUS.md`. Реальный Docker smoke, межмашинная связь и визуальная приёмка текущего комплекта ожидают пользовательской проверки. Рабочие пароли, сертификаты и конфигурация в ZIP не входят.
