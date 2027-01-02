# Проверки PTS

Команды ниже запускаются из корня репозитория.

| Раздел | Содержимое | Точка входа |
| --- | --- | --- |
| `desktop/frontend/` | Тесты интерфейса Desktop на Vitest | `npm --prefix apps/desktop run test:ui` |
| `android/` | Модульные и инструментальные проверки Android | `./scripts/mobile.sh check --offline` для локальных Gradle-тестов |
| `rust/` | Модульные и интеграционные тесты Rust | `(cd apps/desktop && cargo test --workspace --locked --offline)`, для Sync — `./tests/tooling/server.sh check` |
| `python/` | Тесты скриптов и Python-сервисов, инструменты проверки реального окна | `python3 tests/python/run.py --help` |
| `tooling/` | Smoke-проекты для SDK Android и для Rust, Python и FFmpeg | `./scripts/prepare-android.sh smoke` и `./tests/tooling/prepare-services.sh smoke` |

Python-проверки запускаются по одному набору за раз. Так сервисы с одноимёнными модулями используют свой код и зависимости.

Проверки, требующие устройства Android, отдельного Docker-контейнера, графического сеанса или уже собранного сервера, описаны в руководствах соответствующих компонентов. Централизованные тесты запускают из полной рабочей копии. Rust-модульные тесты, нужные отдельно скопированному Sync, остаются в его исходниках. Для них доступно `cargo test --lib --bins` из папки сервиса. Самостоятельные комплекты разворачиваются из своих папок.
