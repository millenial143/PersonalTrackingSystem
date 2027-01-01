import { useEffect, useRef } from 'react'
import { ContourBackground } from './ContourBackground'
import { contourPalettes } from './ContourFluctuations'

export const backgrounds = [
  ['tide', 'Прилив'],
  ['field', 'Поле'],
  ...contourPalettes.map(({ id, label }) => [id, label]),
]

function light(context, x, y, radius, color, strength) {
  const gradient = context.createRadialGradient(x, y, 0, x, y, radius)
  gradient.addColorStop(0, `rgba(${color},${strength})`)
  gradient.addColorStop(.52, `rgba(${color},${strength * .46})`)
  gradient.addColorStop(1, `rgba(${color},0)`)
  context.fillStyle = gradient
  context.fillRect(x - radius, y - radius, radius * 2, radius * 2)
}

const painters = {
  tide(context, { width, height, time, x, y, presence }) {
    const radius = Math.max(width, height)
    light(context, width * .27 + Math.sin(time / 6500) * width * .09, height * .32, radius * .55, '36,119,150', .17)
    light(context, width * .79, height * (.72 + Math.sin(time / 8200) * .1), radius * .46, '97,86,163', .13)
    if (presence > .002) light(context, x, y, Math.min(430, radius * .55), '139,177,177', presence * .18)
  },
  field(context, { width, height, time, x, y, presence }) {
    light(context, width * .52, height * .47, Math.max(width, height) * .55, '46,104,144', .15)
    const gap = Math.max(34, width / 44)
    for (let row = 0; row * gap < height + gap; row++) {
      for (let column = 0; column * gap < width + gap; column++) {
        const seed = row * 57.31 + column * 36.83
        const baseX = column * gap + Math.sin(seed) * gap * .32
        const baseY = row * gap + Math.cos(seed) * gap * .33
        const dx = x - baseX
        const dy = y - baseY
        const near = presence * Math.exp(-(dx * dx + dy * dy) / 23500)
        const alpha = .085 + .07 * (1 + Math.sin(seed + time / 1700)) / 2 + near * .33
        context.fillStyle = `rgba(155,205,225,${alpha})`
        const dot = 1.4 + near * 1.9
        context.fillRect(baseX + dx * near * .12, baseY + dy * near * .12, dot, dot)
      }
    }
  },
}

export function LandingBackground({ mode }) {
  const palette = contourPalettes.find(({ id }) => id === mode)
  return palette ? <ContourBackground palette={palette} /> : <CanvasBackground mode={mode} />
}

function CanvasBackground({ mode }) {
  const canvas = useRef(null)

  useEffect(() => {
    const element = canvas.current
    const context = element.getContext('2d')
    if (!context) return
    const motion = matchMedia('(prefers-reduced-motion: reduce), (pointer: coarse)')
    let width, height, frame, last, lastPaint
    let time = 0, x = 0, y = 0, presence = 0
    let cursor = null, overFrame = false

    function paint() {
      context.clearRect(0, 0, width, height)
      painters[mode](context, { width, height, time, x, y, presence })
    }

    function resize() {
      width = element.clientWidth
      height = element.clientHeight
      const ratio = Math.min(devicePixelRatio || 1, 1.5)
      element.width = Math.max(1, Math.round(width * ratio))
      element.height = Math.max(1, Math.round(height * ratio))
      context.setTransform(ratio, 0, 0, ratio, 0, 0)
      paint()
    }

    function tick(now) {
      frame = requestAnimationFrame(tick)
      if (lastPaint !== undefined && now - lastPaint < 31) return
      const delta = Math.min(64, now - (last ?? now))
      last = lastPaint = now
      time += delta
      const weight = 1 - Math.exp(-delta / 120)
      const active = cursor && !overFrame
      presence += ((active ? 1 : 0) - presence) * weight
      if (active) {
        x += (cursor.x - x) * weight
        y += (cursor.y - y) * weight
      }
      paint()
    }

    function restart() {
      cancelAnimationFrame(frame)
      last = lastPaint = undefined
      if (motion.matches) {
        time = presence = 0
        paint()
      } else if (!document.hidden) {
        frame = requestAnimationFrame(tick)
      }
    }

    function move(event) {
      if (event.pointerType !== 'mouse') return
      cursor = { x: event.clientX, y: event.clientY }
      if (presence < .02) ({ x, y } = cursor)
      overFrame = event.target instanceof HTMLIFrameElement
    }

    function clear() { cursor = null }
    function leave(event) {
      if (!event.relatedTarget) clear()
      else if (event.relatedTarget instanceof HTMLIFrameElement) overFrame = true
    }
    function checkFrame() {
      if (cursor) overFrame = document.elementFromPoint(cursor.x, cursor.y) instanceof HTMLIFrameElement
    }

    resize()
    restart()
    window.addEventListener('resize', resize)
    window.addEventListener('pointermove', move, { passive: true })
    window.addEventListener('pointerout', leave)
    window.addEventListener('scroll', checkFrame, { passive: true })
    window.addEventListener('blur', clear)
    motion.addEventListener('change', restart)
    document.addEventListener('visibilitychange', restart)
    return () => {
      cancelAnimationFrame(frame)
      window.removeEventListener('resize', resize)
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerout', leave)
      window.removeEventListener('scroll', checkFrame)
      window.removeEventListener('blur', clear)
      motion.removeEventListener('change', restart)
      document.removeEventListener('visibilitychange', restart)
    }
  }, [mode])

  return <canvas ref={canvas} className="landing-background" aria-hidden="true" />
}
