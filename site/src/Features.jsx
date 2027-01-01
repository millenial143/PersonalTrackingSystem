import { AgentDemo } from './AgentDemo'
import { OpticsDemo } from './OpticsDemo'
import { DozzleDemo } from './DozzleDemo'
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
]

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
      {topic.preview()}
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
