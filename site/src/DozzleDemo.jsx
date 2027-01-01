import { useCallback, useEffect, useRef, useState } from 'react'
import { DozzleWaves } from './DozzleWaves'
import './dozzle-demo.css'

const records = [
  { id: 'rec-042', status: 'Готово' },
  { id: 'rec-043', status: 'Распознаётся' },
  { id: 'rec-044', status: 'Ждёт повтора', error: true },
]

const services = [
  { id: 'sync', label: 'Sync' },
  { id: 'whisper', label: 'Whisper' },
  { id: 'ollama', label: 'Ollama', context: 'через шлюз' },
]

const events = [
  { record: 'rec-042', time: '10:14:02', service: 'sync', message: 'Запись принята' },
  { record: 'rec-042', time: '10:14:07', service: 'whisper', message: 'Расшифровка готова' },
  { record: 'rec-042', time: '10:14:11', service: 'ollama', message: 'Ответ модели получен' },
  { record: 'rec-043', time: '10:15:03', service: 'sync', message: 'Запись принята' },
  { record: 'rec-043', time: '10:15:04', service: 'whisper', message: 'Распознавание началось' },
  { record: 'rec-044', time: '10:15:33', service: 'sync', message: 'Запись принята', preview: false },
  { record: 'rec-044', time: '10:15:38', service: 'whisper', message: 'Расшифровка готова' },
  { record: 'rec-044', time: '10:15:42', service: 'ollama', message: 'Модель недоступна · 503', error: true },
  { record: 'rec-044', time: '10:15:43', service: 'sync', message: 'Назначен повтор' },
]

const initial = { record: null, run: 0, phase: 'idle', manual: false }
const autoplayDelay = 4000
const manualPause = 10000
const serviceNames = Object.fromEntries(services.map(service => [service.id, service.label]))

function nextSelection(previous, record, manual) {
  return { record, manual, run: previous.run + 1, phase: 'incoming' }
}

function ContainerLog({ service, matching }) {
  return <article className="dozzle-container" data-dozzle-container={service.id}>
    <h4>
      {service.label}{service.context && <small>{service.context}</small>}
      <small className="dozzle-log-label">Логи</small>
    </h4>
    <ul className="dozzle-lines">
      {events.filter(event => event.service === service.id && event.preview !== false).map(event =>
        <li key={event.time} data-recording-id={event.record}
          data-dozzle-match={event.record === matching ? 'true' : undefined}
          className={event.error ? 'dozzle-error' : undefined}>
          <code>{event.record}</code> <span>{event.message}</span>
        </li>)}
    </ul>
  </article>
}

function RecordingTimeline({ record, phase }) {
  const arrived = phase === 'arrived'
  return <article className="dozzle-output" data-dozzle-output="" aria-busy={phase !== 'idle' && !arrived}>
    <h3>История записи</h3>
    <div className="dozzle-result">
      <p className="dozzle-empty" data-visible={phase === 'idle'} aria-hidden={phase !== 'idle'}>Выберите запись</p>
      <p className="dozzle-empty" data-visible={phase !== 'idle' && !arrived} aria-hidden={phase === 'idle' || arrived}>Сопоставляем события…</p>
      {records.map(item => {
        const visible = arrived && record.id === item.id
        return <div key={item.id} className="dozzle-timeline" data-visible={visible} aria-hidden={!visible}>
          <div className="dozzle-timeline-heading">
            <code>{item.id}</code>
            <span className={item.error ? 'dozzle-error' : undefined}>{item.status}</span>
          </div>
          <ol>
            {events.filter(event => event.record === item.id).map((event, index) =>
              <li key={event.time} data-dozzle-event={visible ? '' : undefined} className={event.error ? 'dozzle-error' : undefined}
                style={{ '--dozzle-stagger': `${index * 45}ms` }}>
                <div className="dozzle-event-source"><time dateTime={event.time}>{event.time}</time><b>{serviceNames[event.service]}</b></div>
                <p>{event.message}</p>
              </li>)}
          </ol>
        </div>
      })}
    </div>
  </article>
}

export function DozzleDemo() {
  const stageRef = useRef(null)
  const resumeAfter = useRef(0)
  const [visible, setVisible] = useState(false)
  const [selection, setSelection] = useState(initial)
  const onPhase = useCallback((phase, run) => {
    setSelection(previous => previous.run === run && previous.phase !== 'arrived'
      ? { ...previous, phase }
      : previous)
  }, [])

  useEffect(() => {
    const stage = stageRef.current
    let inView = false
    const syncVisibility = () => setVisible(inView && !document.hidden)
    const observer = new IntersectionObserver(([entry]) => {
      inView = entry.isIntersecting && entry.intersectionRatio >= .18
      syncVisibility()
    }, { threshold: .18 })
    observer.observe(stage)
    document.addEventListener('visibilitychange', syncVisibility)
    return () => {
      observer.disconnect()
      document.removeEventListener('visibilitychange', syncVisibility)
    }
  }, [])

  useEffect(() => {
    if (!visible) return undefined

    function advance() {
      if (document.hidden) return
      setSelection(previous => {
        if (previous.run !== selection.run) return previous
        const index = records.findIndex(item => item.id === previous.record)
        const next = records[(index + 1) % records.length]
        return nextSelection(previous, next.id, false)
      })
    }

    const delay = selection.manual
      ? Math.max(0, resumeAfter.current - performance.now())
      : autoplayDelay
    const timer = setTimeout(advance, delay)
    return () => clearTimeout(timer)
  }, [selection.manual, selection.run, visible])

  function chooseRecord(record) {
    resumeAfter.current = performance.now() + manualPause
    setSelection(previous => nextSelection(previous, record, true))
  }

  const matching = selection.phase === 'sources' || selection.phase === 'arrived' ? selection.record : null
  const record = records.find(item => item.id === selection.record)
  const announcement = selection.manual && selection.phase === 'arrived'
    ? `История записи ${record.id} готова. ${record.status}.`
    : ''

  return <div className="dozzle-demo">
    <div className="dozzle-stage" ref={stageRef} data-dozzle-phase={selection.phase}>
      <DozzleWaves stageRef={stageRef} run={selection.run} onPhase={onPhase} />
      <div className="dozzle-sources" data-dozzle-source="">
        <h3>Записи</h3>
        <div className="dozzle-records" role="group" aria-label="Записи из примера">
          {records.map(item => <button key={item.id} type="button"
            data-dozzle-record={item.id} aria-pressed={selection.record === item.id}
            onClick={() => chooseRecord(item.id)}>
            <code>{item.id}</code>
            <span className={item.error ? 'dozzle-error' : undefined}>{item.status}</span>
          </button>)}
        </div>
      </div>
      <div className="dozzle-journal">
        <h3>Контейнеры</h3>
        <div className="dozzle-containers">
          {services.map(service => <ContainerLog key={service.id} service={service} matching={matching} />)}
        </div>
      </div>
      <RecordingTimeline record={record} phase={selection.phase} />
    </div>
    <p className="dozzle-announcement" role="status" aria-live="polite">{announcement}</p>
  </div>
}
