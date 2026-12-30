import agentsArt from './assets/feature-agents.webp'
import serverArt from './assets/feature-server.webp'
import voiceArt from './assets/feature-voice.webp'
import diaryArt from './assets/feature-diary.webp'
import './features.css'

const topics = [
  {
    id: 'agents',
    title: 'Работа с агентами',
    paragraphs: [
      'Подключите агента через MCP. Он сможет читать, создавать и обновлять задачи в проектах, к которым вы дали ему доступ.',
      'Возьмите готовый модуль с правилами трекера и добавьте свои: команды сборки, проверки и порядок работы. PTS собирает AGENTS.md из выбранных модулей, а общие инструкции можно подключить к нескольким проектам.',
    ],
    links: [['Подключить агента', 'README.md#подключение-агента-через-mcp'], ['Собрать AGENTS.md', 'docs/AGENTS_MODULES.md']],
  },
  {
    id: 'server',
    title: 'Развёртывание на своём сервере',
    paragraphs: [
      'Запустите сервер синхронизации, Whisper и Ollama в Docker. Их можно разместить на одной машине или разнести. Если у Whisper и Ollama общая видеокарта, они используют её по очереди.',
      'Выберите модель обработки и задайте отдельные инструкции для задач и дневника.',
    ],
    links: [['Развернуть сервисы', 'docs/DEPLOYMENT_QUICKSTART.md'], ['Настроить обработку', 'docs/RECORDING_PROCESSING.md']],
  },
  {
    id: 'voice',
    title: 'Голосовые задачи на Android',
    paragraphs: [
      'Выберите проект и надиктуйте задачу. После обработки в трекере появится карточка с названием и описанием.',
      'Запись можно поставить на паузу и продолжить. Если сети нет, запись останется на телефоне до отправки.',
    ],
    links: [['Руководство Android', 'apps/mobile/README.md']],
  },
  {
    id: 'diary',
    title: 'Дневник для Obsidian',
    paragraphs: [
      'Надиктуйте запись, а PTS расшифрует её и сохранит заметку Markdown в выбранной папке.',
      'При обработке PTS предложит заголовок, определит темы и добавит ссылки между заметками. Размечать темы вручную не нужно.',
    ],
    links: [['Как обрабатываются записи', 'docs/RECORDING_PROCESSING.md']],
  },
]

const illustrations = { agents: agentsArt, server: serverArt, voice: voiceArt, diary: diaryArt }
const repo = 'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/'

function Feature({ topic }) {
  return (
    <article className="feature-item" id={'feature-' + topic.id}>
      <img className="feature-art" src={illustrations[topic.id]} width={560} height={390} loading="lazy" decoding="async" alt="" />
      <div className="feature-copy">
        <h3>{topic.title}</h3>
        {topic.paragraphs.map(paragraph => <p key={paragraph}>{paragraph}</p>)}
        <div className="feature-links">{topic.links.map(([label, path]) => <a key={path} href={repo + path}>{label} ↗</a>)}</div>
      </div>
    </article>
  )
}

export function Features() {
  return (
    <section className="feature-section" aria-labelledby="features-title">
      <header className="feature-header">
        <h2 id="features-title">Возможности PTS</h2>
      </header>
      <div className="feature-list">
        {topics.map(topic => <Feature key={topic.id} topic={topic} />)}
      </div>
    </section>
  )
}
