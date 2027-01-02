import { useEffect, useId, useRef, useState } from 'react'
import './agent-demo.css'

const actions = [
  { id: 'pts', label: 'PTS', rule: 'Записать итог', status: 'Записывает итог в PTS' },
  { id: 'github', label: 'GitHub', rule: 'Подготовить PR', status: 'Готовит черновик PR' },
  { id: 'crm', label: 'CRM', rule: 'Отметить задачу в CRM', status: 'Отмечает задачу в CRM' },
  { id: 'ci', label: 'CI', rule: 'Запустить проверки', status: 'Запускает проверки в CI' },
  { id: 'chat', label: 'Чат', rule: 'Сообщить о результате', status: 'Сообщает о результате в чате команды' },
]

function initiallyEnabled(id, optionalRulesOff) {
  return !optionalRulesOff || (id !== 'ci' && id !== 'chat')
}

const read = { id: 'read', status: 'Читает AGENTS.md', duration: 1100 }
const work = { id: 'work', status: 'Выполняет задачу', duration: 1750 }
const end = { id: 'end', status: 'Задача выполнена', duration: 850 }
const core = [390, 278]
const cameraPitch = 41 * Math.PI / 180
const pitchCos = Math.cos(cameraPitch)
const perspective = Math.sin(cameraPitch) / 1960
const signalDuration = 680
const orbits = [
  [104, -2.71, -.00018],
  [185, -.2, .00022],
  [267, 1.66, .00017],
  [350, 4.53, .00013],
  [185, -.2 + Math.PI, .00022],
  [267, 1.66 + Math.PI, .00017],
]
const orbitGuides = orbits.slice(0, 4).map(([radius]) => {
  const ratio = radius * perspective
  const conic = 1 - ratio ** 2
  return {
    rx: radius / Math.sqrt(conic),
    ry: radius * pitchCos / conic,
    cy: radius * pitchCos * ratio / conic,
  }
})

function point(index, elapsed) {
  const [radius, start, speed] = orbits[index]
  const angle = start + elapsed * speed
  const x = radius * Math.cos(angle)
  const y = radius * Math.sin(angle)
  const scale = 1 / (1 - y * perspective)
  return [core[0] + x * scale, core[1] + y * pitchCos * scale, scale]
}

function transform([x, y, scale = 1]) {
  return `translate(${x} ${y}) scale(${scale})`
}

function position(el, point) {
  el.setAttribute('transform', transform(point))
}

function curve(from, to, bend) {
  const dx = to[0] - from[0], dy = to[1] - from[1]
  return [from, [from[0] + dx * .28 - dy * bend, from[1] + dy * .28 + dx * bend],
    [from[0] + dx * .72 - dy * bend, from[1] + dy * .72 + dx * bend], to]
}

function drawPath(el, [a, b, c, d]) {
  el.setAttribute('d', `M${a[0]} ${a[1]} C${b[0]} ${b[1]} ${c[0]} ${c[1]} ${d[0]} ${d[1]}`)
}

function along(points, t) {
  const u = 1 - t
  return [0, 1].map(i => u ** 3 * points[0][i] + 3 * u ** 2 * t * points[1][i]
    + 3 * u * t ** 2 * points[2][i] + t ** 3 * points[3][i])
}

function Glyph({ id }) {
  switch (id) {
    case 'read': return <path d="M-7-10H3L8-5V10H-7ZM3-10V-5H8M-3 0H4M-3 4H4" />
    case 'work': return <path d="M0-12 12 0 0 12-12 0ZM0-4 4 0 0 4-4 0Z" />
    case 'pts': return <path d="M-9-8H9V8H-9ZM-5 0-1 4 5-4" />
    case 'github': return <><path d="M-5-7V8M5-7V-2Q5 3-5 3" /><circle cx="-5" cy="-8" r="2" /><circle cx="5" cy="-8" r="2" /><circle cx="-5" cy="8" r="2" /></>
    case 'crm': return <path d="M-10-7H10V8H-10ZM-10-3H10M-4 2-1 5 5 0" />
    case 'ci': return <path d="M-9-7H9V7H-9ZM-5-3-2 0-5 3M1 3H5" />
    case 'chat': return <path d="M-10-8H10V5H2L-3 9V5H-10ZM-5-3H5M-5 1H2" />
  }
}

function Scene({ paused, updates, panel, onStatus, optionalRulesOff }) {
  const svg = useRef(null)
  const shell = useId()
  const hoverGlow = useId()
  const elapsed = useRef({ motion: 0, cycle: 0 })
  const settings = useRef({ paused, updates })
  useEffect(() => {
    settings.current = { paused, updates }
  }, [paused, updates])

  useEffect(() => {
    const stage = svg.current
    const links = actions.map(({ id }) => ({
      path: stage.querySelector(`[data-link="${id}"]`),
      packet: stage.querySelector(`[data-packet="${id}"]`),
      node: stage.querySelector(`[data-planet="${id}"]`),
      updatePulse: stage.querySelector(`[data-rule-pulse="${id}"]`),
      updateLine: stage.querySelector(`[data-rule-link="${id}"]`),
    }))
    const rotor = stage.querySelector('.agent-core-rotor')
    const readNode = stage.querySelector('[data-planet="read"]')
    const media = matchMedia('(prefers-reduced-motion: reduce)')
    const rules = actions.map(({ id }) => ({ enabled: initiallyEnabled(id, optionalRulesOff), update: null, travel: 0 }))
    let visible = false, frame, last, lastStep
    function draw(time) {
      frame = undefined
      const delta = Math.min(40, time - (last ?? time))
      last = time
      const setting = settings.current
      const reduced = media.matches
      actions.forEach(({ id }, index) => {
        const rule = rules[index]
        const update = setting.updates[id]
        if (!update) return
        if (rule.update !== update) {
          rule.update = update
          rule.travel = 0
        }
        rule.travel = reduced ? signalDuration * 2 : rule.travel + (setting.paused ? 0 : delta)
        if (rule.travel >= signalDuration * 2) rule.enabled = update.enabled
      })
      const steps = [read, work, ...actions.flatMap((action, index) =>
        rules[index].enabled ? [{ ...action, duration: 1050 }] : []), end]
      const cycleDuration = steps.reduce((sum, step) => sum + step.duration, 0)
      if (!setting.paused) {
        if (!reduced) elapsed.current.motion += delta
        elapsed.current.cycle += delta
      }
      elapsed.current.cycle %= cycleDuration
      const centers = actions.map((_, index) => point(index + 1, reduced ? 0 : elapsed.current.motion))
      const documentCenter = point(0, reduced ? 0 : elapsed.current.motion)
      const matrix = stage.getScreenCTM()
      const bounds = stage.getBoundingClientRect()
      let phase = elapsed.current.cycle
      const step = steps.find(item => {
        if (phase < item.duration) return true
        phase -= item.duration
        return false
      })
      const active = step.id
      if (active !== lastStep) {
        onStatus(step.status)
        lastStep = active
      }
      actions.forEach(({ id }, index) => {
        const { path, packet, node, updateLine, updatePulse } = links[index]
        const rule = rules[index]
        const using = rule.enabled
        const trajectory = curve(core, centers[index], -.28)
        position(node, centers[index])
        node.dataset.off = !using
        path.dataset.enabled = using
        drawPath(path, trajectory)
        packet.dataset.visible = using && !reduced
        const flow = (elapsed.current.motion / (1850 + index * 190) + index * .24) % 1
        position(packet, along(trajectory, flow))

        const updating = !!rule.update && rule.travel < signalDuration * 2 && !!matrix
        updateLine.dataset.visible = updating
        updatePulse.dataset.visible = updating
        if (!updating) return
        const firstLeg = rule.travel < signalDuration
        const rect = panel.current.querySelector(`[data-rule="${id}"]`).getBoundingClientRect()
        const start = (rect.right < bounds.left
          ? new DOMPoint(rect.right + 4, rect.top + rect.height / 2)
          : new DOMPoint(rect.left + rect.width / 2, rect.bottom + 5)).matrixTransform(matrix.inverse())
        const route = firstLeg
          ? curve([start.x, start.y], documentCenter, -.25)
          : curve(documentCenter, core, -.25)
        drawPath(updateLine, route)
        position(updatePulse, along(route, rule.travel % signalDuration / signalDuration))
      })

      rotor.setAttribute('transform', `rotate(${reduced ? 0 : (elapsed.current.motion / 16) % 360})`)

      position(readNode, documentCenter)

      if (visible && !document.hidden) frame = requestAnimationFrame(draw)
    }

    function refresh() {
      cancelAnimationFrame(frame)
      last = undefined
      if (visible && !document.hidden) frame = requestAnimationFrame(draw)
    }
    const observer = new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; refresh() })
    observer.observe(stage)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      observer.disconnect()
      document.removeEventListener('visibilitychange', refresh)
      cancelAnimationFrame(frame)
    }
  }, [panel, onStatus, optionalRulesOff])

  return <svg ref={svg} className="agent-orbit-map" viewBox="0 0 780 625" aria-hidden="true">
    <defs>
      <radialGradient id={shell} cx="30%" cy="24%" r="80%">
        <stop stopColor="#3f697f" />
        <stop offset=".48" stopColor="var(--landing-panel-raised)" />
        <stop offset="1" stopColor="var(--landing-panel)" />
      </radialGradient>
      <radialGradient id={hoverGlow}>
        <stop offset=".52" stopColor="var(--accent)" stopOpacity="0" />
        <stop offset=".68" stopColor="var(--accent)" stopOpacity=".31" />
        <stop offset="1" stopColor="var(--accent)" stopOpacity="0" />
      </radialGradient>
    </defs>
    <g className="agent-orbits" transform={`translate(${core})`}>
      {orbitGuides.map(guide => <ellipse key={guide.rx} {...guide} />)}
    </g>
    {actions.map(({ id }) => <path key={id} data-link={id} className="agent-link" data-enabled={initiallyEnabled(id, optionalRulesOff)} />)}
    {actions.map(({ id }) => <path key={id} data-rule-link={id} className="agent-module-link" />)}
    {actions.map(({ id }) => <circle key={id} data-packet={id} className="agent-packet" r="3" />)}
    {actions.map(({ id }) => <circle key={id} data-rule-pulse={id} className="agent-module-pulse" r="4" />)}
    <g className="agent-core" transform={`translate(${core})`}>
      <circle className="agent-core-halo" r="44" />
      <circle className="agent-node-light" fill={`url(#${shell})`} r="35" />
      <g transform="translate(0 -13)">
        <g className="agent-core-rotor">
          <circle cx="0" cy="-16" r="2" />
          <path d="M-15 5a16 16 0 0 0 10 10M15-5A16 16 0 0 0 5-15" />
        </g>
        <g className="agent-glyph"><Glyph id="work" /></g>
      </g>
      <text y="22">Агент</text>
    </g>
    <g data-planet="read" className="agent-node agent-file-node" transform={transform(point(0, 0))}>
      <circle className="agent-pair-halo" fill={`url(#${hoverGlow})`} r="44" />
      <circle className="agent-node-light" fill={`url(#${shell})`} r="28" />
      <g className="agent-glyph" transform="translate(0 -10)"><Glyph id="read" /></g>
      <text y="11" textLength="43" lengthAdjust="spacingAndGlyphs">AGENTS.md</text>
    </g>
    {actions.map(({ id, label }, index) => <g key={id} data-planet={id} className="agent-node"
      transform={transform(point(index + 1, 0))}>
      <circle className="agent-pair-halo" fill={`url(#${hoverGlow})`} r="39" />
      <circle className="agent-node-light" fill={`url(#${shell})`} r="25" />
      <g className="agent-glyph" transform="translate(0 -10)"><Glyph id={id} /></g>
      <text y="10" textLength={id === 'github' ? 35 : undefined} lengthAdjust="spacingAndGlyphs">{label}</text>
    </g>)}
  </svg>
}

export function AgentDemo({ optionalRulesOff = false }) {
  const [paused, setPaused] = useState(false)
  const [status, setStatus] = useState(read.status)
  const [updates, setUpdates] = useState({})
  const panel = useRef(null)

  return <section className="agent-demo" aria-label="Демонстрация работы агента">
    <div className="agent-workspace">
      <fieldset ref={panel} className="agent-module" tabIndex={0}>
        <legend>Модуль AGENTS.md</legend>
        {actions.map(action => <label key={action.id} data-rule={action.id}>
          <input type="checkbox" checked={updates[action.id]?.enabled ?? initiallyEnabled(action.id, optionalRulesOff)} onChange={event => {
            const enabled = event.target.checked
            setUpdates(previous => ({ ...previous, [action.id]: { enabled } }))
          }} />{action.rule}
        </label>)}
      </fieldset>
      <div className="agent-stage">
        <Scene paused={paused} updates={updates} panel={panel} onStatus={setStatus} optionalRulesOff={optionalRulesOff} />
      </div>
    </div>
    <div className="agent-task">
      <div><p>Пробная задача: исправить форму записи</p><p className="agent-status">{status}</p></div>
      <div className="agent-actions">
        <button type="button" onClick={() => setPaused(value => !value)}>{paused ? 'Продолжить' : 'Пауза'}</button>
      </div>
    </div>
  </section>
}
