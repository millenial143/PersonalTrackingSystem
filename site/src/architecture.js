const sync = 'services/sync-server/README.md'
const speech = 'services/whisper/README.md'
const model = 'services/llm-server/README.md'
export const groups = [
  ['Задачи и записи', [
    ['desktop','ПК (Linux)','Десктоп для задач и проектов. Синхронизация соединяет локальные данные с вашим сервером.','README.md',0,0],
    ['mobile','Телефон','Мобильное приложение записывает голос и отправляет записи на сервер.','apps/mobile/README.md',0,2],
    ['tls','Caddy','Принимает HTTPS клиентов и проксирует запросы к sync.',sync,1,1],
    ['sync','Sync','Хранит записи, ведёт очередь и передаёт звук на расшифровку.',sync,2,1],
    ['asrtls','Caddy','TLS-вход сервиса распознавания речи.',speech,3,0],
    ['whisper','Whisper','Получает MP3 и возвращает расшифровку речи.',speech,4,0],
    ['processor','Processor','Получает текст от sync и проверяет результат обработки.','services/sync-server/processor/README.md',3,2],
    ['llmtls','Caddy','TLS-вход шлюза языковой модели.',model,4,2],
    ['api','Model gateway','Передаёт запрос модели и управляет её загрузкой.',model,4,3],
    ['ollama','Ollama','Выполняет модель и возвращает ответ шлюзу.',model,3,3],
  ], [['desktop','tls'],['mobile','tls'],['tls','sync'],['sync','asrtls'],['asrtls','whisper'],['sync','processor'],['processor','llmtls'],['llmtls','api'],['api','ollama']]],
]
export const nodes = groups[0][1]

export const serviceTech = {
  desktop: 'Tauri · React',
  mobile: 'Kotlin · Android',
  tls: 'Go',
  sync: 'Rust · SQLite',
  asrtls: 'Go',
  whisper: 'Python · FastAPI',
  processor: 'Python · FastAPI',
  llmtls: 'Go',
  api: 'Python · FastAPI',
  ollama: 'Go',
}
