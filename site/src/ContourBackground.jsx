import { useEffect, useRef } from 'react'
import { ContourFluctuations } from './ContourFluctuations'

const wavePeriod = 576
const travelTime = 18000
const repeatRise = 86
const stripeSlope = -repeatRise / wavePeriod

function drawContours(context, width, height) {
  const lastX = width + 12
  context.lineWidth = 1
  context.strokeStyle = 'rgba(126,185,208,.16)'
  context.beginPath()
  for (let row = 0; row * 42 < height - stripeSlope * width + 42; row += 1) {
    for (let x = 0; x <= lastX; x += 12) {
      const phase = (x % wavePeriod) / wavePeriod * Math.PI * 2
      const y = repeatRise + row * 42 + stripeSlope * x
        + 17 * Math.sin(phase + row * .49) + 5 * Math.sin(phase * 2 - row * .34)
      if (x === 0) context.moveTo(x, y)
      else context.lineTo(x, y)
    }
  }
  context.stroke()
}

export function ContourBackground({ palette }) {
  const root = useRef(null)
  const base = useRef(null)
  const spot = useRef(null)

  useEffect(() => {
    const layer = root.current
    const canvas = base.current
    const context = canvas.getContext('2d')
    if (!context) return

    const motion = matchMedia('(prefers-reduced-motion: reduce)')
    const drift = canvas.animate([
      { transform: 'translate(0,0)' },
      { transform: `translate(-${wavePeriod}px,${repeatRise}px)` },
    ], {
      duration: travelTime,
      iterations: Infinity,
      easing: 'linear',
    })
    canvas.style.top = `${-repeatRise}px`

    function resize() {
      const width = Math.max(1, layer.clientWidth)
      const height = Math.max(1, layer.clientHeight)
      const ratio = Math.min(devicePixelRatio || 1, 1.5)
      const canvasWidth = width + wavePeriod
      const canvasHeight = height + repeatRise
      canvas.width = Math.max(1, Math.round(canvasWidth * ratio))
      canvas.height = Math.max(1, Math.round(canvasHeight * ratio))
      canvas.style.width = `${canvasWidth}px`
      canvas.style.height = `${canvasHeight}px`
      context.setTransform(canvas.width / canvasWidth, 0, 0, canvas.height / canvasHeight, 0, 0)
      drawContours(context, canvasWidth, height)
    }

    function syncMotion() {
      if (motion.matches || document.hidden) {
        drift.pause()
        if (motion.matches) drift.currentTime = 0
      } else {
        drift.play()
      }
    }

    resize()
    syncMotion()
    window.addEventListener('resize', resize)
    motion.addEventListener('change', syncMotion)
    document.addEventListener('visibilitychange', syncMotion)
    return () => {
      drift.cancel()
      window.removeEventListener('resize', resize)
      motion.removeEventListener('change', syncMotion)
      document.removeEventListener('visibilitychange', syncMotion)
    }
  }, [])

  useEffect(() => {
    const glow = spot.current
    const pointerMotion = matchMedia('(hover: hover) and (pointer: fine) and (prefers-reduced-motion: no-preference)')
    let frame
    let target

    function hide() {
      cancelAnimationFrame(frame)
      frame = undefined
      glow.removeAttribute('data-visible')
    }

    function positionSpot() {
      frame = undefined
      const visible = glow.hasAttribute('data-visible')
      glow.style.transitionProperty = visible ? '' : 'opacity'
      glow.style.transform = `translate3d(${target.x}px,${target.y}px,0)`
      glow.setAttribute('data-visible', '')
    }

    function move(event) {
      if (!pointerMotion.matches || event.pointerType !== 'mouse') return
      if (event.target instanceof HTMLIFrameElement) {
        hide()
        return
      }
      target = { x: event.clientX, y: event.clientY }
      if (frame === undefined) frame = requestAnimationFrame(positionSpot)
    }

    function leave(event) {
      if (!event.relatedTarget || event.relatedTarget instanceof HTMLIFrameElement) hide()
    }

    window.addEventListener('pointermove', move, { passive: true })
    window.addEventListener('pointerout', leave)
    window.addEventListener('blur', hide)
    pointerMotion.addEventListener('change', hide)
    document.addEventListener('visibilitychange', hide)
    return () => {
      hide()
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerout', leave)
      window.removeEventListener('blur', hide)
      pointerMotion.removeEventListener('change', hide)
      document.removeEventListener('visibilitychange', hide)
    }
  }, [])

  return <div ref={root} className="landing-background contour-background" aria-hidden="true">
    <ContourFluctuations palette={palette} />
    <div ref={spot} className="contour-cursor" />
    <div className="contour-grain" />
    <canvas ref={base} className="contour-base" />
  </div>
}
