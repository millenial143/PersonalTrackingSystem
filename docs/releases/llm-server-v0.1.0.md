# LLM server 0.1.0

Первый самостоятельный ZIP универсального шлюза FastAPI → Ollama с HTTPS, ключом, проверкой контекста phi4 и управлением моделью/GPU. `/v1/generate` принимает сообщения и возвращает результат модели. Прикладные промпты, LangChain и проверка задачи находятся в processor сервера синхронизации.

Артефакт: `pts-llm-server-0.1.0.zip`. Первая настройка: `python3 configure.py --init-gpu-state`, затем `docker compose up -d --build`. Нужны Docker, Compose с `env_file.format: raw`, Python 3 и NVIDIA Container Toolkit. Загрузка phi4 выполняется отдельно; можно подключить существующее хранилище Ollama согласно README.

Whisper на общей GPU должен использовать тот же каталог состояния, GPU ID и UID:GID. Не пересоздавайте существующее состояние. Unit- и TCP-проверки описаны в `specs/IMPLEMENTATION_STATUS.md`; реальная GPU, освобождение VRAM и смысл результатов русской генерации остаются отдельной приёмкой. Этот выпуск не реализует LLM-обработку дневника.
