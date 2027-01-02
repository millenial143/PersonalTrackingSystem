import { useLayoutEffect, useRef } from 'react'

const journalArrival = 1170
const duration = 1640
const yellow = '#ffefb0'

function getGeometry(stage) {
  const box = stage.getBoundingClientRect()
  const active = stage.querySelector('[data-dozzle-source]')
  const journal = stage.querySelector('[data-dozzle-output]')
  const containers = [...stage.querySelectorAll('[data-dozzle-container]')]
  if (!active || !journal || containers.length !== 3 || !box.width || !box.height) return null

  function local(element) {
    const rect = element.getBoundingClientRect()
    return {
      left: rect.left - box.left,
      right: rect.right - box.left,
      top: rect.top - box.top,
      bottom: rect.bottom - box.top,
      centerY: (rect.top + rect.bottom) / 2 - box.top,
    }
  }

  const source = local(active)
  const receiver = local(journal)
  const stack = containers.map(local)
  const stacked = receiver.top >= stack.at(-1).bottom - 2
  const left = Math.min(...stack.map(container => container.left))
  const right = Math.max(...stack.map(container => container.right))
  const originX = stacked ? (source.left + source.right) / 2 : Math.min(source.right - 2, left - 12)
  const originY = stacked ? source.bottom - 2 : source.centerY
  const screen = Math.max(right + 1, Math.min(receiver.left + 5, box.width))
  const journalX = stacked ? right - 35 : screen
  const journalY = stacked ? receiver.top : receiver.centerY
  const gaps = stack.slice(0, -1).map((container, index) => (container.bottom + stack[index + 1].top) / 2)
  const toSlit = gaps.map(gap => Math.hypot(right - originX, gap - originY))
  const routes = gaps.map((gap, index) => toSlit[index] + Math.hypot(journalX - right, journalY - gap))
  // The farther route sets one speed for the incident and both outgoing fronts.
  const speed = Math.max(...routes) / journalArrival
  const slitArrivals = toSlit.map(distance => distance / speed)
  const toContainer = stacked ? stack[0].top - originY : left - originX

  return {
    width: box.width,
    height: box.height,
    receiver,
    stack,
    stacked,
    left,
    right,
    originX,
    originY,
    screen,
    gaps,
    speed,
    slitArrivals,
    firstSlitArrival: Math.min(...slitArrivals),
    lastSlitArrival: Math.max(...slitArrivals),
    sourceArrival: Math.max(0, toContainer / speed),
  }
}

function clip(context, x, y, width, height, paint) {
  if (width <= 0 || height <= 0) return
  context.save()
  context.beginPath()
  context.rect(x, y, width, height)
  context.clip()
  paint()
  context.restore()
}

function ease(value) {
  const t = Math.min(1, Math.max(0, value))
  return t * t * (3 - 2 * t)
}

function wavefronts(context, x, y, radius, spacing, start, end, opacity, stroke = yellow) {
  if (opacity <= 0) return
  for (let crest = 0; crest < 5; crest += 1) {
    const distance = radius - crest * spacing
    if (distance <= 0) continue
    const strength = opacity * (1 - crest * .16) * ease(distance / 16) * (1 - .25 * ease(distance / 240))
    context.beginPath()
    context.arc(x, y, distance, start, end)
    context.strokeStyle = stroke
    context.lineWidth = 9
    context.globalAlpha = strength * .055
    context.stroke()
    context.lineWidth = 5.4
    context.globalAlpha = strength * .12
    context.stroke()
    context.lineWidth = 2.8
    context.globalAlpha = strength * .24
    context.stroke()
    context.lineWidth = 1.1
    context.globalAlpha = strength * .75
    context.stroke()
  }
}

function incidentStrength(geometry, elapsed, opacity) {
  const rise = Math.min(140, Math.max(1, geometry.sourceArrival))
  return opacity * ease(elapsed / rise) * (1 - ease((elapsed - geometry.lastSlitArrival) / 190))
}

function splitStrength(elapsed, departure, opacity) {
  const rise = (journalArrival - departure) / 5
  return opacity * ease((elapsed - departure) / rise) * (1 - ease((elapsed - journalArrival + 40) / (duration - journalArrival + 40)))
}

function drawOpening(context, left, right, gap, opening, paint, color) {
  const top = gap - opening / 2
  const shade = context.createLinearGradient(0, top, 0, top + opening)
  shade.addColorStop(0, 'transparent')
  shade.addColorStop(.34, color)
  shade.addColorStop(.66, color)
  shade.addColorStop(1, 'transparent')
  clip(context, left, top, right - left, opening, () => paint(shade))
}

function fringes(context, x, top, bottom, right, gaps, progress, color) {
  const distance = Math.max(12, x - right)
  for (let y = top + 8; y < bottom; y += 6) {
    const pathDifference = Math.hypot(distance, y - gaps[0]) - Math.hypot(distance, y - gaps[1])
    const intensity = Math.cos(pathDifference * Math.PI / 23) ** 4
    const width = 8 + 22 * intensity
    const gradient = context.createRadialGradient(x, y, 0, x, y, width)
    gradient.addColorStop(0, color)
    gradient.addColorStop(1, 'transparent')
    context.save()
    context.translate(x, y)
    context.scale(1, .14)
    context.translate(-x, -y)
    context.globalAlpha = intensity * progress * .28
    context.fillStyle = gradient
    context.fillRect(x - width, y - width, width * 2, width * 2)
    context.restore()
  }
}

function drawHorizontal(context, geometry, elapsed, opacity, color) {
  const { height, receiver, stack, left, right, originX, originY, screen, gaps, speed, slitArrivals } = geometry
  const incident = incidentStrength(geometry, elapsed, opacity)
  if (incident > 0) {
    const paint = stroke => wavefronts(context, originX, originY, elapsed * speed, 19, -Math.PI / 2, Math.PI / 2,
      .78 * incident, stroke)
    const shade = context.createLinearGradient(originX, 0, left + 1, 0)
    shade.addColorStop(0, 'transparent')
    shade.addColorStop(.24, color)
    shade.addColorStop(1, color)
    clip(context, originX, 0, left - originX, height, () => paint(shade))
    for (const [index, gap] of gaps.entries()) {
      drawOpening(context, left, right, gap, stack[index + 1].top - stack[index].bottom, paint, color)
    }
  }

  if (elapsed < geometry.firstSlitArrival) return
  context.globalCompositeOperation = 'lighter'
  const shade = context.createLinearGradient(right, 0, screen + 4, 0)
  shade.addColorStop(0, color)
  shade.addColorStop(.61, color)
  shade.addColorStop(1, 'transparent')
  clip(context, right, 0, screen - right + 4, height, () => {
    for (const [index, gap] of gaps.entries()) {
      const departure = slitArrivals[index]
      const strength = splitStrength(elapsed, departure, opacity)
      wavefronts(context, right, gap, (elapsed - departure) * speed, 23, -Math.PI / 2, Math.PI / 2, .72 * strength, shade)
    }
  })
  if (elapsed >= journalArrival - 90) {
    const fringeGlow = opacity * ease((elapsed - journalArrival + 90) / 150)
      * (1 - ease((elapsed - journalArrival) / (duration - journalArrival)))
    fringes(context, screen, receiver.top, receiver.bottom, right, gaps, fringeGlow, color)
  }
}

function drawStacked(context, geometry, elapsed, opacity, color) {
  const { width, receiver, stack, left, right, originX, originY, gaps, speed, slitArrivals } = geometry
  const top = stack[0].top
  const incident = incidentStrength(geometry, elapsed, opacity)
  if (incident > 0) {
    const paint = stroke => wavefronts(context, originX, originY, elapsed * speed, 16, 0, Math.PI,
      .74 * incident, stroke)
    const shade = context.createLinearGradient(0, originY, 0, top)
    shade.addColorStop(0, 'transparent')
    shade.addColorStop(.32, color)
    shade.addColorStop(1, color)
    clip(context, 0, originY, width, top - originY, () => paint(shade))
    for (const [index, gap] of gaps.entries()) {
      drawOpening(context, left, right, gap, stack[index + 1].top - stack[index].bottom, paint, color)
    }
  }
  if (elapsed < geometry.firstSlitArrival) return
  context.globalCompositeOperation = 'lighter'
  const lastBottom = stack.at(-1).bottom
  for (const [index, gap] of gaps.entries()) {
    const departure = slitArrivals[index]
    const strength = splitStrength(elapsed, departure, opacity)
    const paint = stroke => wavefronts(context, right, gap, (elapsed - departure) * speed, 18, 0, Math.PI, .82 * strength, stroke)
    const shade = context.createLinearGradient(0, gap, 0, receiver.top)
    shade.addColorStop(0, color)
    shade.addColorStop(.72, color)
    shade.addColorStop(1, 'transparent')
    clip(context, right, gap, width - right, lastBottom - gap, () => paint(shade))
    clip(context, 0, lastBottom, width, receiver.top - lastBottom, () => paint(shade))
  }
}

export function DozzleWaves({ stageRef, run, onPhase }) {
  const canvasRef = useRef(null)
  const lastFrame = useRef(null)

  useLayoutEffect(() => {
    if (!run) return undefined

    const canvas = canvasRef.current
    const stage = stageRef.current
    const context = canvas.getContext('2d')
    const preference = window.matchMedia('(prefers-reduced-motion: reduce)')
    if (!context || !stage || preference.matches || document.hidden) {
      lastFrame.current = null
      context?.clearRect(0, 0, canvas.width, canvas.height)
      onPhase('sources', run)
      onPhase('arrived', run)
      return undefined
    }

    let geometry
    let raf
    let sources = false
    let arrived = false
    const start = performance.now()
    const outgoing = lastFrame.current

    function measure() {
      geometry = getGeometry(stage)
      if (!geometry) return
      const ratio = Math.min(window.devicePixelRatio || 1, 1.5)
      const width = Math.ceil(geometry.width * ratio)
      const height = Math.ceil(geometry.height * ratio)
      if (canvas.width === width && canvas.height === height) return
      canvas.width = width
      canvas.height = height
      context.setTransform(ratio, 0, 0, ratio, 0, 0)
    }

    function reveal(elapsed) {
      if (!sources && elapsed >= (geometry?.sourceArrival ?? journalArrival)) {
        sources = true
        onPhase('sources', run)
      }
      if (!arrived && elapsed >= journalArrival) {
        arrived = true
        onPhase('arrived', run)
      }
    }

    const color = getComputedStyle(canvas).getPropertyValue('--gallery-apricot').trim() || yellow

    function paint(geometry, elapsed, opacity) {
      context.save()
      if (geometry.stacked) drawStacked(context, geometry, elapsed, opacity, color)
      else drawHorizontal(context, geometry, elapsed, opacity, color)
      context.restore()
    }

    function clear() {
      context.save()
      context.resetTransform()
      context.clearRect(0, 0, canvas.width, canvas.height)
      context.restore()
    }

    function frame(now) {
      const elapsed = now - start
      reveal(elapsed)
      if (geometry) {
        clear()
        if (outgoing && elapsed < 180) {
          paint(outgoing.geometry, outgoing.elapsed, 1 - ease(elapsed / 180))
        }
        if (elapsed < duration) {
          paint(geometry, elapsed, 1)
          lastFrame.current = { geometry, elapsed }
        }
      }
      if (elapsed < duration) raf = requestAnimationFrame(frame)
      else {
        lastFrame.current = null
        watcher.disconnect()
      }
    }

    function stopIfNeeded() {
      if (!preference.matches && !document.hidden) return
      cancelAnimationFrame(raf)
      lastFrame.current = null
      reveal(duration)
      clear()
      watcher.disconnect()
    }

    const watcher = new ResizeObserver(measure)
    measure()
    watcher.observe(stage)
    preference.addEventListener('change', stopIfNeeded)
    document.addEventListener('visibilitychange', stopIfNeeded)
    raf = requestAnimationFrame(frame)
    return () => {
      cancelAnimationFrame(raf)
      watcher.disconnect()
      preference.removeEventListener('change', stopIfNeeded)
      document.removeEventListener('visibilitychange', stopIfNeeded)
    }
  }, [stageRef, run, onPhase])

  return <canvas ref={canvasRef} className="dozzle-wave-field" aria-hidden="true"
    style={{ position: 'absolute', inset: 0, width: '100%', height: '100%', pointerEvents: 'none' }} />
}
