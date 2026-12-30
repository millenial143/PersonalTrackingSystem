import { useState } from 'react'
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

const layouts = ['Журнал', 'Развороты', 'Оглавление', 'Витрина', 'Справочник']
const repo = 'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/'

function Illustration({ id }) {
  return (
    <figure className={'feature-art feature-art-' + id} aria-hidden="true">
      {id === 'agents' && <>
        <div className="feature-art-modules"><span>Трекер</span><span>Сборка</span><span>Тесты</span></div>
        <span className="feature-art-arrow">↓</span><strong>AGENTS.md</strong>
      </>}
      {id === 'server' && <>
        <div className="feature-art-host"><span>Sync</span><span>Whisper</span><span>Ollama</span></div>
        <span className="feature-art-arrow">↕</span><strong>Свой сервер · Docker</strong>
      </>}
      {id === 'voice' && <>
        <div className="feature-art-phone"><small>Android</small><div className="feature-art-wave">{[12, 21, 31, 15, 26, 19, 9].map((height, index) => <i key={index} style={{ height }} />)}</div></div>
        <span className="feature-art-arrow">→</span><strong>Задача</strong>
      </>}
      {id === 'diary' && <>
        <div className="feature-art-note"><small>Дневник.md</small><strong>Заметка дня</strong><span>[[Темы]] · [[Заметки]]</span></div>
      </>}
    </figure>
  )
}

function Feature({ topic }) {
  return (
    <article className="feature-item" id={'feature-' + topic.id}>
      <Illustration id={topic.id} />
      <div className="feature-copy">
        <h3>{topic.title}</h3>
        {topic.paragraphs.map(paragraph => <p key={paragraph}>{paragraph}</p>)}
        <div className="feature-links">{topic.links.map(([label, path]) => <a key={path} href={repo + path}>{label} ↗</a>)}</div>
      </div>
    </article>
  )
}

export function Features() {
  const [variant, choose] = useState(0)
  return (
    <section className={'feature-section feature-layout-' + variant} aria-labelledby="features-title">
      <header className="feature-header">
        <h2 id="features-title">Возможности PTS</h2>
        <label>Вариант оформления <select value={variant} onChange={event => choose(Number(event.target.value))}>
          {layouts.map((label, index) => <option key={label} value={index}>{index + 1}. {label}</option>)}
        </select></label>
      </header>
      <div className="feature-body">
        {variant === 2 && <nav className="feature-index" aria-label="Возможности PTS">
          {topics.map(topic => <a key={topic.id} href={'#feature-' + topic.id} onClick={event => {
            event.preventDefault()
            document.getElementById('feature-' + topic.id)?.scrollIntoView()
          }}>{topic.title}</a>)}
        </nav>}
        <div className="feature-list">
          {topics.map(topic => variant === 4 ? (
            <details key={topic.id} open>
              <summary>{topic.title}</summary>
              <Feature topic={topic} />
            </details>
          ) : <Feature key={topic.id} topic={topic} />)}
        </div>
      </div>
    </section>
  )
}
