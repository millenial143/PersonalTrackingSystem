import { useEffect, useLayoutEffect, useReducer, useRef, useState } from 'react'
import './gpu-demo.css'

const layouts = ['Пульт', 'Табло', 'Терминал', 'Конвейер', 'Осциллограмма']
const service = { asr: 'Whisper', llm: 'Ollama' }
const playbackRate = 1.5
const tickMs = 320 / playbackRate
const collapseMs = tickMs * 3 * .24 * 4
const travelMs = tickMs * 3 * .76
const flightTicks = Math.ceil((collapseMs + travelMs) / tickMs)
const pauseTicks = 1
const doneSlots = 3
const serviceTicks = { asr: 6, llm: 7 }
const stage = { asr: 'Распознавание', llm: 'Обработка текста' }
const job = id => ({ id, stage: 'asr' })
const initial = mode => ({ mode, queue: [job(1), job(2), job(3)], next: 4, batchSize: 2, phase: null, batch: [], active: { asr: null, llm: null }, tick: 0, nextDispatch: { asr: 0, llm: 0 }, generation: 0, owner: 'free', signal: null, completed: [], completedCount: 0, message: 'Sync готов отправить первую запись.' })
const number = id => String(id).padStart(2, '0')
const columns = { asr: 'Голос', llm: 'Расшифровка', done: 'Готовая запись' }

function RecordLabel({ id, lane }) {
  return <span className="gpu-record-label"><b>{number(id)}</b><span>{columns[lane]}</span></span>
}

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
      nextDispatch: { ...next.nextDispatch, [stage]: time + pauseTicks },
      batch: next.batch.filter(item => item !== id),
      queue: stage === 'asr' ? [...next.queue, { id, stage: 'llm' }].sort((a, b) => a.id - b.id) : next.queue,
      completed: stage === 'llm' ? [id, ...next.completed].slice(0, doneSlots) : next.completed,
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
      { duration: 720 / playbackRate, easing: 'ease-out' },
    )
    return () => animation.cancel()
  }, [value])
  return <>{'  "' + name + '": '}<span ref={element}>{JSON.stringify(value)}</span>{comma ? ',\n' : '\n'}</>
}

function Flight({ active, direction, board }) {
  const packet = useRef(null)
  useLayoutEffect(() => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return
    const el = packet.current
    const root = board.current
    const row = root.querySelector('[data-flight-slot="' + active.id + '"]')
    const destination = root.querySelector('[data-gpu-service="' + active.stage + '"]')
    const sourceLabel = row?.querySelector('.gpu-record-label')
    if (!row || !sourceLabel || !destination) return
    const box = root.getBoundingClientRect()
    const target = destination.getBoundingClientRect()
    const origin = row.getBoundingClientRect()
    const labelWidth = sourceLabel.getBoundingClientRect().width
    const x = origin.left - box.left - root.clientLeft
    const y = origin.top - box.top - root.clientTop
    const dx = target.left + target.width / 2 - origin.left - origin.width / 2
    const dy = target.top + target.height / 2 - origin.top - origin.height / 2
    Object.assign(el.style, { left: x + 'px', top: y + 'px', width: origin.width + 'px', height: origin.height + 'px' })
    el.firstElementChild.style.inlineSize = labelWidth + 'px'
    const compactWidth = Math.min(origin.width, origin.height)
    const inset = (origin.width - compactWidth) / 2
    const compact = { width: compactWidth + 'px', borderRadius: '.75rem' }
    const duration = tickMs * flightTicks
    const split = collapseMs / duration
    const labelFade = split * Math.min(.65, .8 * (origin.width - labelWidth) / Math.max(origin.width - compactWidth, 1))
    const fadeDistance = Math.max(.12, Math.min(
      .32,
      (target.width - compactWidth) / (2 * Math.max(Math.abs(dx), 1)),
      (target.height - origin.height) / (2 * Math.max(Math.abs(dy), 1)),
    ))
    const fadeStart = 1 - fadeDistance
    const glow = {
      backgroundColor: 'var(--accent)',
      color: '#172131',
      borderTopColor: 'var(--accent)',
      boxShadow: '0 0 1.3rem #fff1a8c9',
    }
    const frames = [
      { transform: 'translate(0,0)', width: origin.width + 'px', opacity: 1, offset: 0 },
      { ...glow, ...compact, transform: `translate(${inset}px,0)`, opacity: 1, offset: split },
      { ...glow, ...compact, transform: `translate(${inset + dx * fadeStart}px,${dy * fadeStart}px)`, opacity: 1, offset: split + (1 - split) * fadeStart },
      { ...glow, ...compact, transform: `translate(${dx + inset}px,${dy}px)`, opacity: 0, offset: 1 },
    ]
    const timing = { duration, direction: direction === 'return' ? 'reverse' : 'normal', fill: 'both', easing: 'ease-in-out' }
    const motionAnimation = el.animate(frames, timing)
    const labelAnimation = el.animate(
      [
        { '--gpu-label-opacity': 1 },
        { '--gpu-label-opacity': 0, offset: labelFade },
        { '--gpu-label-opacity': 0 },
      ],
      timing,
    )
    return () => { motionAnimation.cancel(); labelAnimation.cancel() }
  }, [active, board, direction])

  const lane = direction === 'return' ? (active.stage === 'asr' ? 'llm' : 'done') : active.stage
  return <div ref={packet} className="gpu-flight gpu-record" aria-hidden="true"><RecordLabel id={active.id} lane={lane} /></div>
}

export function GpuDemo({ concept }) {
  const [picked, choose] = useState(0)
  const [auto, setAuto] = useState(true)
  const [playing, setPlaying] = useState(false)
  const [state, dispatch] = useReducer(update, 'shared', initial)
  const variant = concept ? concept - 1 : picked
  const shared = state.mode === 'shared'
  const board = useRef(null)
  const pausedAnimations = useRef(new Set())
  const active = Object.values(state.active).filter(Boolean)
  const flights = active.map(item => [item, inFlight(item, state.tick)]).filter(([, direction]) => direction)
  const returningDone = inFlight(state.active.llm, state.tick) === 'return'
  const completed = state.completed.slice(0, doneSlots - Number(returningDone))
  const rows = [...state.queue, ...flights.map(([item, direction]) => ({
    ...item, lane: direction === 'return' ? item.stage === 'asr' ? 'llm' : 'done' : item.stage, direction,
  })), ...completed.map(id => ({ id, lane: 'done' }))].sort((a, b) => b.id - a.id)
  const drained = !state.queue.length && !active.length && state.owner === 'free'
  useEffect(() => {
    let visible = false
    const syncVisibility = () => setPlaying(visible && !document.hidden)
    const observer = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting
      syncVisibility()
    })
    observer.observe(board.current)
    document.addEventListener('visibilitychange', syncVisibility)
    return () => {
      observer.disconnect()
      document.removeEventListener('visibilitychange', syncVisibility)
    }
  }, [])
  useLayoutEffect(() => {
    const paused = pausedAnimations.current
    if (playing && !paused.size) return
    const animations = board.current.getAnimations({ subtree: true })
    for (const animation of paused) {
      if (!animations.includes(animation)) {
        paused.delete(animation)
      } else if (playing) {
        animation.play()
        paused.delete(animation)
      }
    }
    if (playing) return
    for (const animation of animations) {
      if (animation.playState !== 'running') continue
      animation.pause()
      paused.add(animation)
    }
  }, [playing, state])
  useEffect(() => {
    if (!playing || drained) return
    const timer = setInterval(() => dispatch({ type: 'tick' }), tickMs)
    return () => clearInterval(timer)
  }, [playing, drained])
  useEffect(() => {
    if (!playing || !auto || !drained) return
    const timer = setTimeout(() => dispatch({ type: 'replenish' }), 1350 / playbackRate)
    return () => clearTimeout(timer)
  }, [playing, auto, drained])
  return <>
  <p className="gpu-explain">{shared ? 'Sync сначала отправляет пачку в Whisper, затем на обработку текста. Новые записи ждут следующего раунда.' : 'В демо Whisper и Ollama работают параллельно. Каждый сервис берёт следующую запись для своего этапа.'}</p>
  <div className="gpu-controls">
    {!concept && <label>Вариант <select value={picked} onChange={event => choose(Number(event.target.value))}>{layouts.map((name, index) => <option key={name} value={index}>{name}</option>)}</select></label>}
    <div className="gpu-mode-tabs" role="group" aria-label="Режим обработки">
      {['shared', 'default'].map(mode => <button key={mode} type="button" aria-pressed={mode === state.mode} onClick={() => mode !== state.mode && dispatch({ type: 'mode', mode })}>{mode === 'shared' ? 'Shared' : 'Default'}</button>)}
    </div>
  </div>
  <div ref={board} className={'gpu-board gpu-layout-' + variant}>
    {flights.map(([item, direction]) => <Flight key={item.id + '-' + direction} active={item} direction={direction} board={board} />)}
    <section className="gpu-sync" aria-label="Очередь Sync">
      <header><h3>Sync <span>{state.queue.length} в очереди</span></h3>
        <div className="gpu-actions"><button type="button" disabled={state.queue.length >= 24} onClick={() => dispatch({ type: 'add' })}>+ Добавить запись</button><button type="button" onClick={() => setAuto(!auto)}>{auto ? 'Пауза автоподачи' : 'Включить автоподачу'}</button></div>
      </header>
      <div className="gpu-columns">
        {Object.entries(columns).map(([lane, title]) => {
          const items = rows.filter(item => (item.lane ?? item.stage) === lane)
          return <div className="gpu-column" data-lane={lane} key={lane}>
            <h4>{title}</h4>
            <div className="gpu-queue-viewport">
              {items.length ? <ul className="gpu-jobs">
                {items.map(item => <li className="gpu-record" key={item.id} data-flight-slot={item.direction ? item.id : undefined}>
                  <RecordLabel id={item.id} lane={lane} />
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
      {shared ? <article className="gpu-json">
        <h3>Общая GPU</h3>
        <div className="gpu-signals" aria-hidden="true"><i key={'whisper' + state.generation + state.owner} className={state.signal === 'whisper' ? 'on' : ''}>→</i><span>state.json</span><i key={'llm' + state.generation + state.owner} className={state.signal === 'llm' ? 'on' : ''}>←</i></div>
        <pre>{'{\n'}<GpuValue name="owner" value={state.owner} comma /><GpuValue name="generation" value={state.generation} comma /><GpuValue name="phase" value={state.owner === 'free' ? 'idle' : 'active'} />{'}'}</pre>
      </article> : <p className="gpu-independent">Независимые ресурсы</p>}
      <Service kind="llm" active={state.active.llm} moving={inFlight(state.active.llm, state.tick)} />
    </section>
    <div className={variant === 4 ? 'gpu-status gpu-status-scope' : 'gpu-status'}>
      <p role="status">{state.message}</p><small>Готово: {state.completedCount}</small>
    </div>
  </div>
  </>
}

export function GpuSection({ children }) {
  return <section className="gpu-section" aria-labelledby="gpu-title" style={{ '--gpu-time-scale': 1 / playbackRate }}>
    <h2 id="gpu-title">Режим Shared GPU</h2>
    <p className="gpu-lead">Одна видеокарта для распознавания речи и обработки текста. Добавьте записи и сравните, как Sync отправляет их в двух режимах.</p>
    {children}
    <a className="gpu-guide" href="https://github.com/millenial143/PersonalTrackingSystem/blob/develop/services/whisper/README.md">Настройка общей видеокарты ↗</a>
  </section>
}
