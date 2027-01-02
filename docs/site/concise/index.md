# Personal Tracking System

Personal Tracking System хранит задачи на компьютере и связывает проекты с локальными папками. Приложение показывает личные задачи и задачи проектов в общих списках. В карточке можно указать описание, даты, подзадачи и итог работы.

Desktop работает без сервера. Для обмена между устройствами можно развернуть собственный сервер синхронизации. Android-клиент записывает голосовые задачи и дневник. Отдельные сервисы Whisper и LLM обрабатывают записи; их можно подключить позднее. Внешний агент получает доступ к задачам через MCP с выбранными правами.

## Если вы хотите пользоваться приложением

1. [Запустите desktop](start.md).
2. [Подключите проект и создайте задачу](usage.md).
3. При необходимости [настройте сервер и Android](server.md).

## Если вы изучаете устройство проекта

[Архитектура](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/specs/site/concise/architecture.md) описывает хранение, синхронизацию и обработку записей. На странице [проверок](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/specs/site/concise/verification.md) указано, что подтверждают тесты и какие сценарии требуют отдельной приёмки.

[Другой вариант документации](../personal/index.md) описывает те же возможности в другом стиле. Требования проекта собраны в [спецификации](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/specs/SPECIFICATION.md), а результаты реализации и проверок записаны в [журнале реализации](https://github.com/millenial143/PersonalTrackingSystem/blob/develop/specs/IMPLEMENTATION_STATUS.md).
