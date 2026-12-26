# Настроить сервер и устройства

Сервер синхронизации нужен для обмена между desktop и Android. Whisper и LLM нужны для обработки голосовых записей и разворачиваются отдельно. Их можно подключить после запуска sync.

## Подготовить сервер

На сервере нужны Python 3.10+, Docker и Compose 2.30+. Из репозитория запустите `./deploy.sh plan sync` и следуйте инструкциям по переносу самостоятельного комплекта. Архив из `HEAD` содержит закоммиченные исходники. Проверьте его состав перед передачей.

В подготовленном комплекте выполните:

```sh
./deploy.sh doctor sync
./deploy.sh configure sync
```

Помощник проверяет зависимости и запускает штатный диалог первой настройки. Для уже настроенной папки используйте её `configure.py`, как предлагает помощник. Укажите адрес, доступный устройствам, и интерфейс для входящих подключений. При необходимости оставьте адреса Whisper и LLM пустыми. Затем в папке `services/sync-server` выполните:

```sh
docker compose up -d --build
docker compose ps
```

Для телефона `localhost` обозначает сам телефон. Для подключения по сети используйте доступный ему адрес сервера. [Полная инструкция sync](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/services/sync-server/README.md) описывает TLS и выдачу ключей.

## Подключить desktop и Android

1. Выдайте отдельные ключи с ролями `desktop` и `mobile` по инструкции sync. Храните их в приватных файлах.
2. В desktop откройте «Настройки приложения → Синхронизация». Укажите адрес сервера и ключ `desktop`. Для внутреннего TLS добавьте публичный CA сервера sync.
3. Проверьте подключение и синхронизируйте базу desktop. После первой синхронизации проекты смогут появиться на телефоне.
4. Подготовьте Android-инструменты, выполните `./mobile.sh build` и установите `artifacts/mobile/PersonalTrackingSystem-debug.apk`. В Android укажите адрес, ключ `mobile` и публичный CA sync. Нажмите «Сохранить и проверить», затем обновите проекты.

Сохраните `.cache/mobile-tools/mobile-app/debug.keystore` для последующих обновлений APK. Не удаляйте приложение с неотправленными записями ради смены подписи. [Инструкция Android](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/apps/mobile/README.md).

## Подключить обработку записей

На машине обработки выполните планы `./deploy.sh plan whisper` и `./deploy.sh plan llm`. Подготовьте каждый сервис по его инструкции: [Whisper](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/services/whisper/README.md) и [LLM](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/services/llm-server/README.md). Запуск Compose и подготовка моделей выполняются отдельно.

Передайте в настройки sync доступные HTTPS-адреса и ключи сервисов. Для внутреннего TLS передайте также их публичные CA. У Whisper и LLM отдельные CA. Приватные ключи сертификатов остаются на машинах обработки. Для общей GPU выберите `shared` в обоих сервисах и sync, укажите один GPU ID и общий локальный каталог состояния. Используйте одинаковый UID:GID для конфигураторов обработки.

При обновлении сохраняйте имя Compose-проекта, постоянные тома и ключи. Для согласованной резервной копии остановите свой стек и сохраните тома и приватную конфигурацию. Не удаляйте тома для исправления запуска. [Полный маршрут развёртывания](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/docs/DEPLOYMENT_QUICKSTART.md).
