import { useCallback, useId, useReducer } from 'react'
import { OpticsScene } from './OpticsScene'
import './optics-demo.css'

const sample = {
  transcript: 'Так, свеча у нас стоит дальше двух фокусных расстояний от собирающей линзы. Ну, тогда изображение на другой стороне, между F и 2F. Оно получается, получается действительное, перевёрнутое и меньше самой свечи.',
  edited: 'Свеча находится дальше 2F от собирающей линзы. По другую сторону линзы, между F и 2F, получается действительное, перевёрнутое и уменьшенное изображение.',
  title: 'Как собирающая линза строит изображение свечи',
}

const lenses = [
  { id: 'edit', label: 'Редактура', prompt: 'Убери повторы и слова-паразиты, поправь пунктуацию. Сохрани смысл, факты и голос автора.' },
  { id: 'topics', label: 'Темы', prompt: 'Выдели темы записи. Добавь теги и ссылки на связанные заметки.' },
  { id: 'title', label: 'Заголовок', prompt: 'Сформулируй короткий заголовок по смыслу заметки.' },
]

const initiallyEnabled = [true, false, false]
const initialInteraction = {
  enabled: initiallyEnabled,
  revision: 0,
  arrived: { enabled: initiallyEnabled, revision: 0, changed: [] },
}

function updateInteraction(previous, action) {
  if (action.type === 'toggle') return {
    ...previous,
    enabled: previous.enabled.map((enabled, index) => index === action.index ? !enabled : enabled),
    revision: previous.revision + 1,
  }
  if (action.revision !== previous.revision || action.revision === previous.arrived.revision) return previous
  const changed = previous.enabled.flatMap((enabled, index) => enabled === previous.arrived.enabled[index] ? [] : [index])
  return {
    ...previous,
    arrived: { enabled: previous.enabled, revision: action.revision, changed },
  }
}

function NoteFlash({ interaction, index }) {
  if (!interaction.changed.includes(index)) return null
  return <span key={interaction.revision} className="optics-note-flash" aria-hidden="true" />
}

function ReceiverFlash({ revision }) {
  if (!revision) return null
  return <span key={revision} className="optics-receiver-flash" aria-hidden="true" />
}

function OpticsNote({ interaction, pending }) {
  const [edited, tagged, titled] = interaction.enabled

  return <article className="optics-document optics-note" data-arrived-revision={interaction.revision} aria-busy={pending}>
    <h3>Заметка Obsidian</h3>
    <div className="optics-document-body">
      <ReceiverFlash revision={interaction.revision} />
      <div className="optics-note-field optics-note-switch" data-output="title">
        <NoteFlash interaction={interaction} index={2} />
        <h4 aria-hidden={!titled}>{sample.title}</h4>
        <h4 aria-hidden={titled}>Без заголовка</h4>
      </div>
      <div className="optics-note-field optics-note-switch" data-output="body">
        <NoteFlash interaction={interaction} index={0} />
        <p aria-hidden={!edited}>{sample.edited}</p>
        <p aria-hidden={edited}>{sample.transcript}</p>
      </div>
      <div className="optics-note-field optics-note-metadata" data-output="topics">
        <NoteFlash interaction={interaction} index={1} />
        <div aria-hidden={!tagged}>
          <p className="optics-note-tags">#физика #оптика</p>
          <p className="optics-note-links">[[Собирающая линза]] · [[Построение изображения]]</p>
        </div>
      </div>
    </div>
  </article>
}

export function OpticsDemo() {
  const promptId = useId()
  const [{ enabled, revision, arrived }, dispatch] = useReducer(updateInteraction, initialInteraction)
  const toggleLens = index => dispatch({ type: 'toggle', index })
  const receive = useCallback(revision => dispatch({ type: 'arrival', revision }), [])
  const descriptions = arrived.changed.map(index =>
    `Шаг «${lenses[index].label}» ${arrived.enabled[index] ? 'включён' : 'выключен'}.`)
  const feedback = descriptions.length
    ? 'Заметка обновлена. ' + descriptions.join(' ')
    : arrived.revision ? 'Заметка без изменений.' : ''

  return <div className="optics-demo" data-revision={revision}>
    <div className="optics-flow">
      <article className="optics-document optics-source">
        <h3>Пример расшифровки</h3>
        <div className="optics-document-body">
          <p data-transcript>{sample.transcript}</p>
        </div>
      </article>
      <div className="optics-apparatus">
        <div className="optics-diagram">
          <OpticsScene enabled={enabled} revision={revision} onToggle={toggleLens} onArrival={receive} />
          <ReceiverFlash revision={arrived.revision} />
        </div>
        <div className="optics-lenses" role="group" aria-label="Линзы и примеры инструкций">
          {lenses.map(({ id, label, prompt }, index) => <div key={id} className="optics-lens">
            <button type="button" data-lens={id} aria-pressed={enabled[index]}
              aria-describedby={promptId + id} onClick={() => toggleLens(index)}>
              <span>{label}</span>
              <span className="optics-lens-indicator" aria-hidden="true" />
            </button>
            <p id={promptId + id}>{prompt}</p>
          </div>)}
        </div>
      </div>
      <OpticsNote interaction={arrived} pending={revision !== arrived.revision} />
    </div>
    <p className="optics-announcement" role="status" aria-live="polite">{feedback}</p>
  </div>
}
