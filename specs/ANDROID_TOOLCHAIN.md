# Подготовка Android без изменения системного окружения

Здесь описаны подготовка Android-инструментов и отдельное проверочное приложение. Продуктовый клиент находится в `apps/mobile`; его сборка и подключение описаны в [README Android](../apps/mobile/README.md). Скрипт поддерживает Linux x86_64, использует Python 3.12+ и не требует `sudo`.

Все SDK, JDK, Gradle, загрузки, кэши, тестовый APK, ключ debug-подписи и AVD находятся в игнорируемой папке `.cache/mobile-tools/`. Системные Java, shell-конфигурация и пользовательские данные PTS не меняются. Обычные `run.sh`, `build.sh` и `check.sh` ничего из этого автоматически не устанавливают.

## Команды

Из корня проекта (для разрешений агенту предпочтителен абсолютный путь к скрипту):

```bash
./scripts/prepare-android.sh install --accept-licenses --with-emulator
./scripts/prepare-android.sh dependency-install
./scripts/prepare-android.sh check
./scripts/prepare-android.sh smoke
./scripts/prepare-android.sh emulator-smoke --offline
```

`install` загружает инструменты и Android SDK. Флаг `--accept-licenses` явно принимает лицензии Android SDK/NDK и запрашиваемых образов в локальном SDK; без него установка прекращается до загрузок. Лицензии выводятся самим `sdkmanager`, принятые лицензии сохраняются в `android-sdk/licenses/`. Без `--with-emulator` большой образ устройства не скачивается. Его можно добавить позже командой `./scripts/prepare-android.sh emulator-install --accept-licenses`.

`dependency-install` скачивает исходники LAME 3.100 с официального SourceForge, проверяет закреплённый SHA256 и распаковывает их в `sources/lame-3.100`. Никакие системные библиотеки не устанавливаются. `check` проверяет наличие основных файлов и запуск Java, Gradle и adb без скачиваний. `smoke` собирает отдельный Kotlin/Compose APK и instrumentation APK, запускает JVM-тест, обрабатывает Room через kapt, компилирует JNI-библиотеку и LAME через CMake/NDK для arm64-v8a и x86_64 и проверяет подпись APK. Для генерации конфигурации LAME используется его upstream `configure` с NDK-компилятором; нужны обычные `sh` и `make`. Первый запуск скачивает Maven-зависимости; после него `smoke --offline` проверяет доступность прогретого кэша. Это сборка отдельного проверочного приложения, а не продуктового клиента; запись голоса здесь не проверяется.

`emulator-smoke` сначала выполняет `smoke`, затем поднимает один headless-эмулятор API36 (1536 MiB RAM, 2 ядра, программная графика), устанавливает проверочные APK и запускает тест JNI, записи/чтения Room и выполнения WorkManager. В тесте генерируется синтетический PCM 16 kHz mono, LAME кодирует его в MP3, Android MediaExtractor проверяет формат и MediaCodec декодирует звук обратно в PCM. Микрофон и пользовательские записи не используются. После проверки запрашивает запуск Compose Activity. Эмулятор и отдельный adb-сервер останавливаются даже при ошибке. Проверка не является визуальной приёмкой интерфейса.

Нужен доступ к `/dev/kvm`. Песочница агента может скрывать устройство, существующее в основной системе: тогда требуется разрешение на запуск этой конкретной команды вне песочницы. При занятых портах 15037, 5580 или 5581 проверка прекращается, чужие процессы не останавливаются. Таймаут загрузки устройства — 5 минут, instrumentation — 2 минуты. Лог: `.cache/mobile-tools/android-emulator-smoke.log`.

Для ручной разработки `./scripts/prepare-android.sh env` печатает экспорты локального окружения. Скрипт сам их не записывает в настройки shell. Сгенерированный APK находится в `.cache/mobile-tools/android-smoke/app/build/outputs/apk/debug/app-debug.apk`.

## Зафиксированная совместимая связка

| Компонент | Версия |
| --- | --- |
| Eclipse Temurin JDK | 17.0.17+10 |
| Gradle / Android Gradle Plugin | 8.13 / 8.13.2 |
| Kotlin / Compose compiler plugin / kapt | 2.2.21 |
| Compose BOM / Activity Compose | 2025.04.01 / 1.10.1 |
| Room / WorkManager | 2.8.3 / 2.10.1 |
| SDK / Build Tools | API36 / 35.0.0 |
| Command-line Tools | 19.0 |
| NDK / CMake | 28.2.13676358 / 3.22.1 |
| LAME | 3.100 |
| JVM JUnit / AndroidX test runner / ext JUnit | 4.13.2 / 1.6.2 / 1.2.1 |
| Минимальная версия тестового приложения | API26 |

Это стабильный воспроизводимый базис, а не утверждение о самых новых версиях. LAME собирается отдельной динамической библиотекой `libmp3lame.so`; LGPL-текст из архива входит в assets проверочного APK. Исходники и точная ссылка доступны через скрипт и `.cache/mobile-tools/android-native-dependencies.json`. Перед распространением продуктового приложения нужно сохранить лицензионные материалы и предоставление соответствующих исходников. Room обрабатывается kapt в проверочном проекте; выбор генератора кода продуктового приложения можно изменить отдельно.

Platform Tools, emulator и ревизия образа API36 устанавливаются из актуального stable-каталога Google; для них зафиксирован идентификатор пакета, но не patch-версия. Фактические версии SDK хранятся в `package.xml` установленных пакетов. Первичные архивы берутся с HTTPS-ресурсов издателей: Gradle проверяется закреплённым SHA256, JDK — SHA256 из метаданных конкретного релиза Adoptium, Command-line Tools — контрольной суммой из каталога Google. Запись установленных архивов сохраняется в `.cache/mobile-tools/android-toolchain.json`. SDK-пакеты загружает и проверяет официальный sdkmanager. Повторный запуск использует совпадающие архивы и уже установленные инструменты.

Планируйте примерно 6–8 GiB для компилятора, SDK/NDK и кэша зависимостей, ещё несколько GiB для эмулятора и образа. Пиковое место больше из-за одновременного хранения архивов и распаковки. Android Studio не требуется. Проект не настраивает физический телефон, USB-права или публикацию APK.

Основания совместимости: [AGP 8.13](https://developer.android.com/build/releases/agp-8-13-0-release-notes), [контрольные суммы Gradle](https://gradle.org/release-checksums/), [Compose compiler](https://developer.android.com/jetpack/androidx/releases/compose-kotlin), [sdkmanager](https://developer.android.com/tools/sdkmanager), [Android emulator CLI](https://developer.android.com/studio/run/emulator-commandline), [Room](https://developer.android.com/jetpack/androidx/releases/room).

Источник LAME и SHA256: [официальный архив 3.100](https://sourceforge.net/projects/lame/files/lame/3.100/lame-3.100.tar.gz/download), `ddfe36cab873794038ae2c1210557ad34857a4b6bdc515785d1da9e175b1da1e`.
