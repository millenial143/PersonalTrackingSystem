import { useEffect, useRef } from 'react'

const galleryObjects = [
  { x: .79, y: .34, size: .34, angle: .46, phase: 0, depth: 1 },
  { x: .94, y: .72, size: .19, angle: -.65, phase: 1.6, depth: .7 },
  { x: .29, y: .78, size: .22, angle: .76, phase: 3.8, depth: .48 },
  { x: .04, y: .21, size: .13, angle: -.18, phase: 2.4, depth: .42 },
]

const galleryFaces = [
  { vertices: [0, 1, 4], hue: 269, fill: .065 },
  { vertices: [1, 2, 4], hue: 257, fill: .11 },
  { vertices: [2, 3, 4], hue: 281, fill: .20 },
  { vertices: [3, 0, 4], hue: 274, fill: .09 },
]

const galleryEdges = [
  { vertices: [[0, 1], [1, 4], [3, 0]], color: '255, 196, 158', opacity: .43 },
  { vertices: [[1, 2], [2, 4]], color: '255, 216, 185', opacity: .50 },
  { vertices: [[2, 3], [3, 4], [0, 4]], color: '242, 165, 121', opacity: .36 },
]

function drawGallery(context, width, height, pointer, offset, time, motion) {
  context.clearRect(0, 0, width, height)
  const scale = Math.min(width * .86, height)
  const fade = .33 + .67 * Math.exp(-Math.max(0, offset) / height)
  const gazeX = motion ? (pointer.x / width - .5) * pointer.strength : 0
  const gazeY = motion ? (pointer.y / height - .5) * pointer.strength : 0
  for (const { x, y, size, angle, phase, depth } of galleryObjects) {
    const swing = time * (.29 + depth * .13) + phase
    const turn = angle + Math.sin(swing) * .19 + gazeX * .09
    const centerX = x * width + (Math.sin(swing * .69) * .038 + gazeX * .052) * width * depth
    const centerY = y * height + (Math.cos(swing * .81) * .047 + gazeY * .055) * height * depth
    const extent = scale * size
    const vertices = [
      [-.66, -.36], [.12, -1.02], [.76, .13], [-.09, .76],
      [.06 + Math.sin(swing) * .20, -.14 + gazeY * .13],
    ].map(([u, v]) => [
      centerX + extent * (u * Math.cos(turn) - v * Math.sin(turn)),
      centerY + extent * (u * Math.sin(turn) + v * Math.cos(turn)),
    ])
    for (const face of galleryFaces) {
      context.beginPath()
      for (const [index, vertex] of face.vertices.entries()) {
        const [px, py] = vertices[vertex]
        if (index === 0) context.moveTo(px, py)
        else context.lineTo(px, py)
      }
      context.closePath()
      context.fillStyle = `hsla(${face.hue}, 59%, 66%, ${face.fill * fade * depth})`
      context.fill()
    }
    for (const edge of galleryEdges) {
      context.beginPath()
      for (const [start, end] of edge.vertices) {
        context.moveTo(...vertices[start])
        context.lineTo(...vertices[end])
      }
      context.strokeStyle = `rgba(${edge.color}, ${edge.opacity * fade * depth})`
      context.lineWidth = 1.4
      context.stroke()
    }
  }
}

export function PhysicsField() {
  const field = useRef(null)

  useEffect(() => {
    const canvas = field.current
    const context = canvas.getContext('2d')
    if (!context) return

    const preference = window.matchMedia('(prefers-reduced-motion: reduce)')
    const pointer = { x: 0, y: 0, strength: 0 }
    const target = { x: 0, y: 0, strength: 0 }
    let frame = 0
    let visible = false
    let width = 0
    let height = 0
    let offset = window.scrollY
    let time = 0
    let previousFrame

    function paint(motion) {
      drawGallery(context, width, height, pointer, offset, motion ? time : 0, motion)
    }

    function draw(timestamp) {
      frame = 0
      if (!visible || document.hidden || !width || !height) return
      if (preference.matches) {
        pointer.strength = 0
        target.strength = 0
        offset = window.scrollY
        previousFrame = undefined
        paint(false)
        return
      }
      const delta = previousFrame === undefined ? 0 : Math.min(.05, (timestamp - previousFrame) / 1000)
      previousFrame = timestamp
      time += delta
      const positionEase = 1 - Math.exp(-delta / .40)
      const strengthEase = 1 - Math.exp(-delta / .36)
      pointer.x += (target.x - pointer.x) * positionEase
      pointer.y += (target.y - pointer.y) * positionEase
      pointer.strength += (target.strength - pointer.strength) * strengthEase
      offset += (window.scrollY - offset) * .17
      paint(true)
      schedule()
    }

    function schedule() {
      if (!frame && visible && !document.hidden) frame = requestAnimationFrame(draw)
    }

    function resize() {
      width = canvas.clientWidth
      height = canvas.clientHeight
      const ratio = Math.min(window.devicePixelRatio || 1, 1.6, Math.sqrt(1600000 / Math.max(1, width * height)))
      const pixelsX = Math.round(width * ratio)
      const pixelsY = Math.round(height * ratio)
      if (!pixelsX || !pixelsY) return
      if (canvas.width !== pixelsX) canvas.width = pixelsX
      if (canvas.height !== pixelsY) canvas.height = pixelsY
      context.setTransform(pixelsX / width, 0, 0, pixelsY / height, 0, 0)
      if (preference.matches) offset = window.scrollY
      paint(!preference.matches)
    }

    function interact(event) {
      if (!visible || document.hidden || preference.matches || (event.pointerType === 'touch' && event.type === 'pointermove')) return
      const box = canvas.getBoundingClientRect()
      const x = event.clientX - box.left
      const y = event.clientY - box.top
      if (x < 0 || y < 0 || x > box.width || y > box.height) {
        relax()
        return
      }
      if (!pointer.strength) {
        pointer.x = x
        pointer.y = y
      }
      Object.assign(target, { x, y, strength: 1 })
      schedule()
    }

    function relax() {
      if (!target.strength) return
      target.strength = 0
      schedule()
    }

    function visibility() {
      if (visible && !document.hidden) schedule()
      else {
        cancelAnimationFrame(frame)
        frame = 0
        previousFrame = undefined
        pointer.strength = 0
        target.strength = 0
      }
    }

    const observer = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting
      visibility()
    })
    const size = new ResizeObserver(resize)
    observer.observe(canvas)
    size.observe(canvas)
    window.addEventListener('pointermove', interact, { passive: true })
    window.addEventListener('pointerdown', interact, { passive: true })
    window.addEventListener('pointerup', relax)
    window.addEventListener('pointercancel', relax)
    window.addEventListener('blur', relax)
    window.addEventListener('scroll', schedule, { passive: true })
    document.documentElement.addEventListener('pointerleave', relax)
    document.addEventListener('visibilitychange', visibility)
    preference.addEventListener('change', schedule)

    return () => {
      cancelAnimationFrame(frame)
      observer.disconnect()
      size.disconnect()
      window.removeEventListener('pointermove', interact)
      window.removeEventListener('pointerdown', interact)
      window.removeEventListener('pointerup', relax)
      window.removeEventListener('pointercancel', relax)
      window.removeEventListener('blur', relax)
      window.removeEventListener('scroll', schedule)
      document.documentElement.removeEventListener('pointerleave', relax)
      document.removeEventListener('visibilitychange', visibility)
      preference.removeEventListener('change', schedule)
    }
  }, [])

  return <canvas className="physics-field" ref={field} aria-hidden="true" />
}
