import { useEffect, useLayoutEffect, useReducer, useRef, useState } from 'react'
import './gpu-demo.css'

const layouts = ['Пульт', 'Табло', 'Терминал', 'Конвейер', 'Осциллограмма']
const service = { asr: 'Whisper', llm: 'Ollama' }
const tickMs = 320
const collapseMs = tickMs * 3 * .24 * 4
const travelMs = tickMs * 3 * .76
const flightTicks = Math.ceil((collapseMs + travelMs) / tickMs)
const pauseTicks = 3
const serviceTicks = { asr: 6, llm: 7 }
const paths = [0, -30, 30, -55, 55]
const stage = { asr: 'Распознавание', llm: 'Обработка текста' }
const job = id => ({ id, stage: 'asr' })
const initial = mode => ({ mode, queue: [job(1), job(2), job(3)], next: 4, batchSize: 2, phase: null, batch: [], active: { asr: null, llm: null }, tick: 0, nextDispatch: { asr: 0, llm: 0 }, generation: 0, owner: 'free', signal: null, completed: [], completedCount: 0, message: 'Sync готов отправить первую запись.' })
const number = id => String(id).padStart(2, '0')

function inFlight(active, time) {
  if (!active) return null
  if (time < active.start + flightTicks) return 'send'
  return time >= active.end - flightTicks ? 'return' : null
}

function start(state, item) {
  const { stage } = item
  const time = state.tick
  return {
    ...state,
    active: { ...state.active, [stage]: { ...item, start: time, end: time + 2 * flightTicks + serviceTicks[stage] } },
    queue: state.queue.filter(record => record.id !== item.id),
    message: `Sync отправил запись ${number(item.id)} ${stage === 'asr' ? 'в Whisper' : 'на обработку текста через Processor → Ollama'}.`,
  }
}

function update(state, action) {
  if (action.type === 'mode') return initial(action.mode)
  if (action.type === 'add') {
    if (state.queue.length >= 24) return state
    return { ...state, next: state.next + 1, queue: [...state.queue, job(state.next)] }
  }
  if (action.type === 'replenish') {
    if (state.queue.length || state.active.asr || state.active.llm || state.owner !== 'free') return state
    return {
      ...state, queue: Array.from({ length: state.batchSize }, (_, index) => job(state.next + index)),
      next: state.next + state.batchSize, batchSize: 5 - state.batchSize,
    }
  }

  const time = state.tick + 1
  let next = { ...state, tick: time }
  for (const stage of ['asr', 'llm']) {
    const current = next.active[stage]
    if (!current || time < current.end) continue
    const { id } = current
    next = {
      ...next,
      active: { ...next.active, [stage]: null },
      nextDispatch: { ...next.nextDispatch, [stage]: time + pauseTicks + 1 },
      batch: next.batch.filter(item => item !== id),
      queue: stage === 'asr' ? [...next.queue, { id, stage: 'llm' }].sort((a, b) => a.id - b.id) : next.queue,
      completed: stage === 'llm' ? [id, ...next.completed].slice(0, 3) : next.completed,
      completedCount: next.completedCount + Number(stage === 'llm'),
      message: stage === 'asr' ? `Запись ${number(id)} распознана и ждёт обработки текста.` : `Запись ${number(id)} обработана.`,
    }
  }

  if (state.mode === 'default') {
    for (const stage of ['asr', 'llm']) {
      if (next.active[stage] || time < next.nextDispatch[stage]) continue
      const item = next.queue.find(entry => entry.stage === stage)
      if (item) next = start(next, item)
    }
    return next
  }

  if (next.active.asr || next.active.llm || time < Math.max(...Object.values(next.nextDispatch))) return next
  let { phase, batch } = next
  if (!batch.length) {
    phase = phase === 'asr' ? 'llm' : 'asr'
    batch = next.queue.filter(item => item.stage === phase).map(item => item.id)
    if (!batch.length && phase === 'asr') {
      phase = 'llm'
      batch = next.queue.filter(item => item.stage === phase).map(item => item.id)
    }
  }
  const item = next.queue.find(entry => entry.stage === phase && batch.includes(entry.id))
  const owner = item ? (item.stage === 'asr' ? 'whisper' : 'llm') : 'free'
  if (next.owner !== 'free' && owner !== next.owner) {
    return { ...next, phase, batch, owner: 'free', signal: next.owner, message: 'Модель освобождает общую GPU перед передачей следующему сервису.' }
  }
  if (!item) return { ...next, phase, batch }
  return start({
    ...next, phase, batch, owner, signal: owner,
    generation: next.generation + Number(owner !== next.owner),
  }, item)
}

function Service({ kind, active, moving }) {
  const running = active?.stage === kind
  return <article data-gpu-service={kind} className={'gpu-service' + (running ? ' gpu-running' : '')}>
    <h3>{service[kind]}</h3>
    <p>{stage[kind]}</p>
    <div className="gpu-service-state">{running ? (moving ? 'Передача записи' : `Запись ${number(active.id)}`) : 'Ожидает'}</div>
    <div className="gpu-progress-track" aria-hidden="true">
      {running && !moving && <div key={active.id} className="gpu-progress" style={{ '--duration': serviceTicks[kind] * tickMs + 'ms' }} />}
    </div>
  </article>
}

function GpuValue({ name, value, comma }) {
  const element = useRef(null)
  const previous = useRef(value)
  useLayoutEffect(() => {
    if (previous.current === value) return
    previous.current = value
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return
    const animation = element.current.animate(
      [{ color: 'var(--accent)', background: '#ffefb038' }, { color: 'inherit', background: 'transparent' }],
      { duration: 720, easing: 'ease-out' },
    )
    return () => animation.cancel()
  }, [value])
  return <>{'  "' + name + '": '}<span ref={element}>{JSON.stringify(value)}</span>{comma ? ',\n' : '\n'}</>
}

function Flight({ active, direction, board, flightStyle }) {
  const packet = useRef(null)
  useLayoutEffect(() => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return
    const el = packet.current
    const root = board.current
    const row = root.querySelector('[data-flight-slot="' + active.id + '"]')
    const destination = root.querySelector('[data-gpu-service="' + active.stage + '"]')
    if (!row || !destination) return
    const box = root.getBoundingClientRect()
    const target = destination.getBoundingClientRect()
    const origin = row.getBoundingClientRect()
    const x = origin.left - box.left - root.clientLeft
    const y = origin.top - box.top - root.clientTop
    const dx = target.left + target.width / 2 - origin.left - origin.width / 2
    const dy = target.top + target.height / 2 - origin.top - origin.height / 2
    Object.assign(el.style, { left: x + 'px', top: y + 'px', width: origin.width + 'px', height: origin.height + 'px' })
    const compactWidth = Math.min(origin.width, origin.height)
    const inset = (origin.width - compactWidth) / 2
    const compact = { width: compactWidth + 'px', borderRadius: '.75rem' }
    const duration = tickMs * flightTicks
    const split = collapseMs / duration
    const easing = ['ease-in-out', 'cubic-bezier(.18,.62,.22,1)', 'linear', 'cubic-bezier(.4,0,.2,1)', 'cubic-bezier(.35,.8,.18,1)'][flightStyle]
    const frames = [
      { transform: 'translate(0,0)', width: origin.width + 'px', borderRadius: '.35rem', offset: 0, easing: 'ease-in-out' },
      { ...compact, transform: `translate(${inset}px,0)`, offset: split, easing },
      { ...compact, transform: `translate(${dx * .52 + paths[flightStyle] + inset}px,${dy * .45}px)`, offset: split + (1 - split) * .45, easing },
      { ...compact, transform: `translate(${dx + inset}px,${dy}px)`, offset: 1 },
    ]
    const timing = { duration, direction: direction === 'return' ? 'reverse' : 'normal', fill: 'both' }
    const motionAnimation = el.animate(frames, timing)
    const labelAnimation = el.firstElementChild.animate(
      [{ opacity: 1 }, { opacity: 0, offset: split * .6 }, { opacity: 0 }],
      timing,
    )
    return () => { motionAnimation.cancel(); labelAnimation.cancel() }
  }, [active, board, direction, flightStyle])

  const label = direction === 'return' ? active.stage === 'asr' ? 'Расшифровка' : 'Готово' : active.stage === 'asr' ? 'Голосовая запись' : 'Расшифровка'
  return <div ref={packet} className={'gpu-flight gpu-motion-' + flightStyle} aria-hidden="true"><span>{number(active.id)} · {label}</span></div>
}

const columns = { asr: 'Голос', llm: 'Расшифровка', done: 'Готовая запись' }

export function GpuDemo({ concept, motion }) {
  const [picked, choose] = useState(0)
  const [auto, setAuto] = useState(true)
  const [state, dispatch] = useReducer(update, 'shared', initial)
  const variant = concept ? concept - 1 : picked
  const flightStyle = motion ? motion - 1 : variant
  const shared = state.mode === 'shared'
  const board = useRef(null)
  const active = Object.values(state.active).filter(Boolean)
  const flights = active.map(item => [item, inFlight(item, state.tick)])
  const rows = [...state.queue, ...flights.map(([item, direction]) => ({
    ...item, lane: direction === 'return' ? item.stage === 'asr' ? 'llm' : 'done' : item.stage, direction,
  })), ...state.completed.map(id => ({ id, lane: 'done' }))].sort((a, b) => b.id - a.id)
  const drained = !state.queue.length && !active.length && state.owner === 'free'
  useEffect(() => {
    const timer = setInterval(() => {
      if (!document.hidden && board.current?.getClientRects().length) dispatch({ type: 'tick' })
    }, tickMs)
    return () => clearInterval(timer)
  }, [])
  useEffect(() => {
    if (!auto || !drained) return
    const timer = setInterval(() => {
      if (!document.hidden && board.current?.getClientRects().length) dispatch({ type: 'replenish' })
    }, 1350)
    return () => clearInterval(timer)
  }, [auto, drained])
  return <div ref={board} className={'gpu-board gpu-layout-' + variant}>
    {flights.map(([item, direction]) => direction && <Flight key={item.id + '-' + direction} active={item} direction={direction} board={board} flightStyle={flightStyle} />)}
    <div className="gpu-controls">
      <div role="group" aria-label="Режим обработки">
        {['shared', 'default'].map(mode => <button key={mode} type="button" aria-pressed={mode === state.mode} onClick={() => mode !== state.mode && dispatch({ type: 'mode', mode })}>{mode === 'shared' ? 'Shared' : 'Default'}</button>)}
      </div>
      {!concept && <label>Вариант <select value={picked} onChange={event => choose(Number(event.target.value))}>{layouts.map((name, index) => <option key={name} value={index}>{name}</option>)}</select></label>}
    </div>
    <p className="gpu-explain">{shared ? 'Sync фиксирует пакет записей для Whisper, затем собирает пакет для обработки текста. Новые записи ждут следующего раунда.' : 'В этой демонстрации Default показывает параллельную работу Whisper и Ollama на независимых ресурсах. Каждый сервис берёт свою следующую запись из очереди.'}</p>
    <section className="gpu-sync" aria-label="Очередь Sync">
      <header><h3>Sync <span>{state.queue.length} в очереди</span></h3>
        <div className="gpu-actions"><button type="button" disabled={state.queue.length >= 24} onClick={() => dispatch({ type: 'add' })}>+ Добавить запись</button><button type="button" onClick={() => setAuto(!auto)}>{auto ? 'Пауза автоподачи' : 'Включить автоподачу'}</button></div>
      </header>
      <div className="gpu-columns">
        {Object.entries(columns).map(([lane, title]) => {
          const items = rows.filter(item => (item.lane ?? item.stage) === lane)
          return <div className="gpu-column" key={lane}>
            <h4>{title}</h4>
            <div className="gpu-queue-viewport">
              {items.length ? <ul className="gpu-jobs">
                {items.map(item => <li key={item.id} data-flight-slot={item.direction ? item.id : undefined}>
                  <b>{number(item.id)}</b>
                  <small>{item.start != null ? 'В работе' : lane === 'done' ? 'Обработана'
                    : shared && state.phase && !state.batch.includes(item.id) && lane === 'asr' ? 'Следующий раунд' : 'Ожидает'}</small>
                </li>)}
              </ul> : <p className="gpu-empty">Пусто</p>}
            </div>
          </div>
        })}
      </div>
    </section>
    <div className="gpu-flow" aria-hidden="true"><span>↓</span><span>↓</span></div>
    <section className={'gpu-services ' + (shared ? 'gpu-shared' : 'gpu-default')} aria-label={shared ? 'Общая GPU' : 'Независимые сервисы'}>
      <Service kind="asr" active={state.active.asr} moving={inFlight(state.active.asr, state.tick)} />
      {shared && <article className="gpu-json">
        <h3>Общая GPU</h3>
        <div className="gpu-signals" aria-hidden="true"><i key={'whisper' + state.generation + state.owner} className={state.signal === 'whisper' ? 'on' : ''}>→</i><span>state.json</span><i key={'llm' + state.generation + state.owner} className={state.signal === 'llm' ? 'on' : ''}>←</i></div>
        <pre>{'{\n'}<GpuValue name="owner" value={state.owner} comma /><GpuValue name="generation" value={state.generation} comma /><GpuValue name="phase" value={state.owner === 'free' ? 'idle' : 'active'} />{'}'}</pre>
      </article>}
      <Service kind="llm" active={state.active.llm} moving={inFlight(state.active.llm, state.tick)} />
    </section>
    <div className="gpu-status"><p role="status">{state.message}</p><small>Готово: {state.completedCount}</small></div>
  </div>
}

export function GpuSection({ children }) {
  return <section className="gpu-section" aria-labelledby="gpu-title">
    <h2 id="gpu-title">Режим Shared GPU</h2>
    <p className="gpu-lead">Одна видеокарта для распознавания речи и обработки текста. Добавьте записи и сравните, как Sync отправляет их в двух режимах.</p>
    {children}
    <a className="gpu-guide" href="https://github.com/millenial143/PersonalTrackingSystem/blob/develop/services/whisper/README.md">Настройка общей видеокарты ↗</a>
  </section>
}
