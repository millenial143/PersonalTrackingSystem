import { useLayoutEffect, useRef } from 'react'

const positions = [.08, .26, .5, .74, .92]
const beamStops = [0, ...positions, 1]

function glassShape(context, x, y, height, radius) {
  context.beginPath()
  context.moveTo(x, y - height)
  context.quadraticCurveTo(x + radius * 2, y, x, y + height)
  context.quadraticCurveTo(x - radius * 2, y, x, y - height)
  context.closePath()
}

function drawGlass(context, { x, y, h, radius, fixed }, lit, hovered, light) {
  const edge = hovered ? light('rgba(255, 239, 177, .86)', .86) : fixed ? 'rgba(166, 206, 219, .52)' : 'rgba(174, 218, 234, .74)'
  const fill = context.createLinearGradient(x - radius, y, x + radius, y)
  fill.addColorStop(0, 'rgba(143, 191, 212, .37)')
  fill.addColorStop(.24, 'rgba(59, 106, 127, .19)')
  fill.addColorStop(.7, 'rgba(88, 130, 148, .28)')
  fill.addColorStop(1, 'rgba(176, 212, 224, .52)')

  glassShape(context, x, y, h, radius)
  context.fillStyle = fill
  context.fill()
  context.lineWidth = hovered ? 1.15 : .65
  context.strokeStyle = edge
  context.stroke()

  const reflection = context.createLinearGradient(x, y - h, x, y + h)
  reflection.addColorStop(0, 'rgba(216, 240, 251, .04)')
  reflection.addColorStop(.24, 'rgba(216, 240, 251, .67)')
  reflection.addColorStop(.54, 'rgba(216, 240, 251, .10)')
  reflection.addColorStop(.84, 'rgba(175, 220, 237, .42)')
  reflection.addColorStop(1, 'rgba(216, 240, 251, .04)')
  context.beginPath()
  context.moveTo(x - 1, y - h + 5)
  context.quadraticCurveTo(x - 1.55 * radius, y - 1, x - 1, y + h - 5)
  context.lineWidth = .9
  context.strokeStyle = reflection
  context.stroke()

  if (lit) {
    const glow = context.createRadialGradient(x, y, 0, x, y, radius + 8)
    glow.addColorStop(0, light('rgba(255, 247, 211, .45)', .45))
    glow.addColorStop(.35, light('rgba(255, 223, 150, .14)', .14))
    glow.addColorStop(1, light('rgba(255, 223, 150, 0)', 0))
    context.fillStyle = glow
    context.fillRect(x - radius - 8, y - radius - 8, (radius + 8) * 2, (radius + 8) * 2)
  }
}

function edgeThrough(context, width, values, reversed = false) {
  for (let index = 1; index < beamStops.length; index += 1) {
    const from = reversed ? beamStops.length - index : index - 1
    const to = reversed ? from - 1 : from + 1
    const x0 = beamStops[from] * width
    const x1 = beamStops[to] * width
    const span = (x1 - x0) * .32
    context.bezierCurveTo(x0 + span, values[from], x1 - span, values[to], x1, values[to])
  }
}

function ribbon(context, width, upper, lower, fill) {
  context.beginPath()
  context.moveTo(0, upper[0])
  edgeThrough(context, width, upper)
  context.lineTo(width, lower.at(-1))
  edgeThrough(context, width, lower, true)
  context.closePath()
  context.fillStyle = fill
  context.fill()
}

function beamProfile(width, enabled) {
  const scale = Math.min(1.05, Math.max(.56, width / 455))
  return [5, 23, ...enabled.map((active, index) => active ? [31, 24, 33][index] : [51, 56, 49][index]), 18, 5]
    .map(radius => radius * scale)
}

function drawBeam(context, width, center, profile, progress, light) {
  context.save()
  const envelope = context.createLinearGradient(0, 0, width, 0)
  envelope.addColorStop(0, light('rgba(255, 217, 131, .55)', .55))
  envelope.addColorStop(.15, light('rgba(255, 211, 121, .79)', .79))
  envelope.addColorStop(.5, light('rgba(255, 226, 156, .76)', .76))
  envelope.addColorStop(.83, light('rgba(255, 216, 141, .84)', .84))
  envelope.addColorStop(1, light('rgba(255, 235, 174, .67)', .67))

  for (let layer = 17; layer > 0; layer -= 1) {
    const depth = layer / 17
    context.globalAlpha = .012 + .074 * (1 - depth) ** 2.45
    ribbon(
      context,
      width,
      profile.map(radius => center - radius * depth),
      profile.map(radius => center + radius * depth),
      envelope,
    )
  }

  const inner = context.createLinearGradient(0, 0, width, 0)
  inner.addColorStop(0, light('rgba(255, 237, 181, .62)', .62))
  inner.addColorStop(.35, light('rgba(255, 239, 180, .28)', .28))
  inner.addColorStop(.67, light('rgba(255, 232, 161, .42)', .42))
  inner.addColorStop(1, light('rgba(255, 246, 198, .64)', .64))
  for (const [index, position] of [-.42, -.14, .15, .41].entries()) {
    const centers = profile.map((radius, stop) => center + (stop === 0 || stop === profile.length - 1
      ? 0
      : radius * position * (stop % 2 === 0 ? 1 : .68)))
    const spread = profile.map((radius, stop) => (stop === 0 || stop === profile.length - 1 ? 1 : radius * (.05 + index * .016)))
    context.globalAlpha = .26
    ribbon(
      context,
      width,
      centers.map((y, stop) => y - spread[stop]),
      centers.map((y, stop) => y + spread[stop]),
      inner,
    )
  }

  if (progress !== null) {
    const x = width * progress
    const radius = Math.max(19, width * .09)
    const pulse = context.createRadialGradient(x, center, 0, x, center, radius)
    pulse.addColorStop(0, light('rgba(255, 247, 206, .84)', .84))
    pulse.addColorStop(.24, light('rgba(255, 227, 151, .35)', .35))
    pulse.addColorStop(1, light('rgba(255, 212, 132, 0)', 0))
    context.globalAlpha = Math.min(1, progress * 9) * .87
    context.fillStyle = pulse
    context.fillRect(x - radius, center - radius, radius * 2, radius * 2)
  }
  context.restore()
}

function drawScene(context, width, height, lifts, profile, hovered, progress, light) {
  context.clearRect(0, 0, width, height)
  const center = height / 2
  const scale = Math.min(1, Math.max(.58, width / 420))
  const lenses = positions.map((position, index) => {
    const fixed = index === 0 || index === positions.length - 1
    const step = index - 1
    const lift = fixed ? 0 : lifts[step]
    return {
      x: width * position,
      y: center - lift * 62 * scale,
      h: (fixed ? 33 : 39) * scale,
      radius: (fixed ? 7 : 12) * scale,
      fixed,
      lit: lift < .13,
    }
  })
  drawBeam(context, width, center, profile, progress, light)
  lenses.forEach((lens, index) => drawGlass(context, lens, lens.lit, !lens.fixed && hovered === index - 1, light))
  return lenses.slice(1, -1)
}

export function OpticsScene({ enabled, revision, onToggle, onArrival }) {
  const canvas = useRef(null)
  const hitAreas = useRef([])
  const hover = useRef(-1)
  const repaint = useRef(null)
  const completedRevision = useRef(0)
  const displayedLifts = useRef(enabled.map(active => active ? 0 : 1))
  const displayedProfile = useRef(null)

  useLayoutEffect(() => {
    const node = canvas.current
    const context = node.getContext('2d')
    const pending = revision !== completedRevision.current
    function arrive() {
      if (!pending) return
      completedRevision.current = revision
      onArrival(revision)
    }
    if (!context) {
      arrive()
      return
    }

    const accent = getComputedStyle(node).getPropertyValue('--gallery-apricot').trim()
    const light = accent
      ? (_, alpha) => `color-mix(in srgb, ${accent} ${alpha * 100}%, transparent)`
      : fallback => fallback
    const motion = window.matchMedia('(prefers-reduced-motion: reduce)')
    const play = pending && !motion.matches
    const targetLifts = enabled.map(active => active ? 0 : 1)
    const originLifts = displayedLifts.current
    const originProfile = displayedProfile.current
    if (!play) displayedLifts.current = targetLifts

    let frame = 0
    let start
    let progress = play ? 0 : null
    let lensProgress = play ? 0 : 1
    function paint() {
      const { width, height } = node.getBoundingClientRect()
      if (width < 1 || height < 1) return
      const ratio = Math.min(window.devicePixelRatio || 1, 2)
      const pixelWidth = Math.round(width * ratio)
      const pixelHeight = Math.round(height * ratio)
      if (node.width !== pixelWidth) node.width = pixelWidth
      if (node.height !== pixelHeight) node.height = pixelHeight
      context.setTransform(ratio, 0, 0, ratio, 0, 0)
      const target = beamProfile(width, enabled)
      displayedProfile.current = originProfile && lensProgress < 1
        ? target.map((value, index) => originProfile[index] + (value - originProfile[index]) * lensProgress)
        : target
      hitAreas.current = drawScene(context, width, height, displayedLifts.current, displayedProfile.current, hover.current, progress, light)
    }

    function pulse(time) {
      if (motion.matches) {
        finishReduced()
        return
      }
      start ??= time
      progress = Math.min(1, (time - start) / 650)
      lensProgress = 1 - (1 - Math.min(1, progress * 2.5)) ** 3
      displayedLifts.current = targetLifts.map((target, index) => originLifts[index] + (target - originLifts[index]) * lensProgress)
      paint()
      if (progress < 1) {
        frame = requestAnimationFrame(pulse)
      } else {
        arrive()
        progress = null
        frame = requestAnimationFrame(paint)
      }
    }

    function finishReduced() {
      if (progress === null) return
      cancelAnimationFrame(frame)
      progress = null
      lensProgress = 1
      displayedLifts.current = targetLifts
      paint()
      arrive()
    }

    function changeMotion(event) {
      if (event.matches) finishReduced()
    }

    const observer = new ResizeObserver(paint)
    observer.observe(node)
    repaint.current = paint
    paint()
    if (play) frame = requestAnimationFrame(pulse)
    else arrive()
    motion.addEventListener('change', changeMotion)
    return () => {
      cancelAnimationFrame(frame)
      motion.removeEventListener('change', changeMotion)
      observer.disconnect()
      repaint.current = null
    }
  }, [enabled, revision, onArrival])

  function lensAt(event) {
    const { left, top } = event.currentTarget.getBoundingClientRect()
    const x = event.clientX - left
    const y = event.clientY - top
    const maximum = Math.min(20, event.currentTarget.clientWidth * .105)
    return hitAreas.current.findIndex(lens => Math.abs(lens.x - x) <= maximum && Math.abs(lens.y - y) <= lens.h + 8)
  }

  function setHover(index, target) {
    if (index === hover.current) return
    hover.current = index
    target.style.cursor = index === -1 ? '' : 'pointer'
    repaint.current?.()
  }

  return (
    <canvas
      ref={canvas}
      className="optics-scene"
      aria-hidden="true"
      style={{ display: 'block', width: '100%', height: 'var(--optics-diagram-height)' }}
      onPointerMove={event => setHover(lensAt(event), event.currentTarget)}
      onPointerLeave={event => setHover(-1, event.currentTarget)}
      onClick={event => {
        const index = lensAt(event)
        if (index >= 0) onToggle?.(index)
      }}
    />
  )
}
