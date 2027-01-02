# Whisper 0.1.0

Первый самостоятельный ZIP сервиса распознавания MP3 с HTTPS и Bearer-ключом. Конфигуратор выбирает OpenAI Whisper или faster-whisper и размер модели; по умолчанию OpenAI medium. Поддерживаются отдельная GPU и протокол общей GPU с LLM.

Артефакт: `pts-whisper-0.1.0.zip`. После распаковки: `python3 configure.py`, затем `docker compose up -d --build`. Нужны Linux, Docker Compose 2.30+, NVIDIA GPU, совместимый с CUDA 12.6 драйвер и NVIDIA Container Toolkit. CPU fallback отсутствует; модели и рабочая конфигурация не включены в ZIP.

Для общей GPU соблюдайте требования каталога состояния, GPU ID и UID:GID из README. Автоматические проверки и изолированная проверка Docker build context описаны в `specs/IMPLEMENTATION_STATUS.md`; они не подтверждают полную CUDA-сборку и реальную GPU-приёмку текущего комплекта.
