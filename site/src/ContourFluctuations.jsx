import { useEffect, useRef } from 'react'

export const contourPalettes = [
  { id: 'contours', label: 'Контуры · Кобальт', rgb: [72, 124, 206], strength: .322 },
  { id: 'contours-ice', label: 'Контуры · Лёд', rgb: [126, 187, 209], strength: .188 },
  { id: 'contours-teal', label: 'Контуры · Бирюза', rgb: [45, 173, 130], strength: .237 },
  { id: 'contours-indigo', label: 'Контуры · Индиго', rgb: [126, 109, 190], strength: .345 },
  { id: 'contours-amber', label: 'Контуры · Янтарь', rgb: [239, 119, 51], strength: .274 },
]

const width = 168
const height = 104
const size = width * height
const frameInterval = 72
const turn = Math.PI * 2
const standingModes = [
  { period: 3.2, phase: .12, strength: .34, shape: (x, y) => Math.cos(3.15 * x + 1.55 * y - .48) * Math.cos(1.7 * y + .78 * x) },
  { period: 4.7, phase: 2.26, strength: .26, shape: (x, y) => Math.sin(2.95 * x - 3.1 * y + .86) },
  { period: 2.85, phase: 4.12, strength: .16, shape: (x, y) => Math.cos(2.7 * x + 4 * y + .27) * Math.cos(2 * x - .51) },
  { period: 5.9, phase: 1.54, strength: .13, shape: (x, y) => Math.sin(3.9 * y - 1.6 * x - .2) * Math.cos(4 * x + .38) },
  { period: 4.15, phase: 5.29, strength: .09, shape: (x, y) => Math.cos(5.3 * x + 2.3 * y + .43) * Math.sin(2.9 * y + 1.3 * x) },
]

let field

function createField() {
  const envelope = new Float32Array(size)
  const modes = standingModes.map(() => new Float32Array(size))
  const weightedSums = standingModes.map(() => 0)
  let weight = 0

  for (let index = 0; index < size; index += 1) {
    const x = 2 * (index % width) / (width - 1) - 1
    const y = 2 * Math.floor(index / width) / (height - 1) - 1
    const fade = Math.exp(-1.22 * (x ** 2 + y ** 2))
    envelope[index] = fade
    weight += fade
    for (let mode = 0; mode < modes.length; mode += 1) {
      const sample = standingModes[mode].shape(x, y)
      const value = 1.65 * sample / (.65 + Math.abs(sample))
      modes[mode][index] = value
      weightedSums[mode] += value * fade
    }
  }

  for (let mode = 0; mode < modes.length; mode += 1) {
    const mean = weightedSums[mode] / weight
    for (let index = 0; index < size; index += 1) {
      // Removing the envelope-weighted mean keeps each mode's net light at zero.
      modes[mode][index] = envelope[index] * (modes[mode][index] - mean) / (1 + Math.abs(mean))
    }
  }

  return { envelope, modes, weight }
}

export function ContourFluctuations({ palette }) {
  const canvas = useRef(null)
  const time = useRef(0)

  useEffect(() => {
    const context = canvas.current.getContext('2d')
    if (!context) return
    const { envelope, modes, weight } = field ??= createField()
    const { rgb, strength } = palette
    const image = context.createImageData(width, height)
    const pixels = image.data
    const amplitudes = new Float32Array(modes.length)
    const shaded = new Float32Array(size)
    const motion = matchMedia('(prefers-reduced-motion: reduce)')
    let timer, last

    for (let pixel = 0; pixel < pixels.length; pixel += 4) {
      pixels[pixel] = rgb[0]
      pixels[pixel + 1] = rgb[1]
      pixels[pixel + 2] = rgb[2]
    }

    function paint(seconds) {
      standingModes.forEach(({ period, phase, strength }, index) => {
        amplitudes[index] = Math.sin(seconds * turn / period + phase) * strength
      })

      let removedLight = 0
      for (let index = 0; index < size; index += 1) {
        let light = envelope[index]
        for (let mode = 0; mode < modes.length; mode += 1) {
          light += modes[mode][index] * amplitudes[mode]
        }
        const shade = light * .6 * Math.max(0, .78 - light / envelope[index])
        shaded[index] = light - shade
        removedLight += shade
      }

      const balance = removedLight / weight
      let carry = 0
      for (let index = 0; index < size; index += 1) {
        const alpha = (shaded[index] + envelope[index] * balance) * strength * 255 + carry
        const rounded = Math.round(alpha)
        pixels[index * 4 + 3] = rounded
        carry = alpha - rounded
      }
      context.putImageData(image, 0, 0)
    }

    function tick() {
      if (document.hidden || motion.matches) return
      const now = performance.now()
      time.current += Math.min(200, now - last) / 1000
      last = now
      paint(time.current)
      timer = setTimeout(tick, frameInterval)
    }

    function restart() {
      clearTimeout(timer)
      if (document.hidden) return
      paint(motion.matches ? 0 : time.current)
      if (!motion.matches) {
        last = performance.now()
        timer = setTimeout(tick, frameInterval)
      }
    }

    restart()
    motion.addEventListener('change', restart)
    document.addEventListener('visibilitychange', restart)
    return () => {
      clearTimeout(timer)
      motion.removeEventListener('change', restart)
      document.removeEventListener('visibilitychange', restart)
    }
  }, [palette])

  return <canvas ref={canvas} className="contour-fluctuations" data-palette={palette.id} width={width} height={height} />
}
