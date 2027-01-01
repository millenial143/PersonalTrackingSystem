import { AgentDemo } from './AgentDemo'
import { OpticsDemo } from './OpticsDemo'
import { DozzleDemo } from './DozzleDemo'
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
      'PTS собирает AGENTS.md из модулей. Добавьте команды сборки и проверок и используйте правила в разных проектах.',
    ],
    links: [['Подключить агента', 'README.md#подключение-агента-через-mcp'], ['Собрать AGENTS.md', 'docs/AGENTS_MODULES.md']],
    preview: () => <div className="agent-preview"><AgentDemo /></div>,
  },
  {
    id: 'optics',
    title: 'Настройте обработку заметок',
    paragraphs: [
      'В PTS можно задать свои инструкции для каждого этапа: как отредактировать расшифровку, подобрать темы и сформулировать заголовок. Добавляйте и убирайте линзы, чтобы увидеть, как каждый этап меняет готовую заметку для Obsidian.',
    ],
    links: [['Настроить обработку заметок', 'docs/RECORDING_PROCESSING.md']],
    preview: () => <OpticsDemo />,
  },
  {
    id: 'dozzle',
    title: 'Журналы сервисов в Dozzle',
    paragraphs: [
      'Смотрите журналы контейнеров в одном окне, даже если сервисы работают на разных машинах. Выберите запись в примере, чтобы найти её события по recording_id.',
    ],
    links: [['Настроить Dozzle', 'services/dozzle/README.md'], ['Читать журналы сервисов', 'docs/SERVICE_LOGS.md']],
    preview: () => <DozzleDemo />,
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

const illustrations = { server: serverArt, voice: voiceArt, diary: diaryArt }
const repo = 'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/'

function Feature({ topic }) {
  return (
    <article className="feature-item" id={'feature-' + topic.id}>
      <div className="feature-copy">
        <h2>{topic.title}</h2>
        <div className="feature-description">
          {topic.paragraphs.map(paragraph => <p key={paragraph}>{paragraph}</p>)}
        </div>
        <div className="feature-links">{topic.links.map(([label, path]) => <a key={path} href={repo + path}>{label} ↗</a>)}</div>
      </div>
      {topic.preview ? topic.preview() : <img className="feature-art" src={illustrations[topic.id]} width={560} height={390} loading="lazy" decoding="async" alt="" />}
    </article>
  )
}

export function Features() {
  return (
    <section className="feature-section" aria-label="Возможности PTS">
      <div className="feature-list">
        {topics.map(topic => <Feature key={topic.id} topic={topic} />)}
      </div>
    </section>
  )
}
