import { useEffect } from 'react'

function usesNativeWheel(target) {
  for (let element = target; element instanceof Element && element !== document.body; element = element.parentElement) {
    if (element.matches('input, select, textarea, iframe, [contenteditable]:not([contenteditable="false"])')) return true
    if (element.scrollHeight <= element.clientHeight && element.scrollWidth <= element.clientWidth) continue
    const style = getComputedStyle(element)
    if ((element.scrollHeight > element.clientHeight && /^(auto|scroll|overlay)$/.test(style.overflowY)) ||
        (element.scrollWidth > element.clientWidth && /^(auto|scroll|overlay)$/.test(style.overflowX))) return true
  }
  return false
}

export function GalleryScroll() {
  useEffect(() => {
    const motion = window.matchMedia('(prefers-reduced-motion: reduce)')
    const scrollRoot = document.scrollingElement
    let frame = 0
    let targetY = 0
    let writtenY = window.scrollY
    let lastTime = 0

    function cancel() {
      cancelAnimationFrame(frame)
      frame = 0
    }

    function tick(time) {
      const currentY = window.scrollY
      if (Math.abs(currentY - writtenY) > 1 || motion.matches) {
        cancel()
        return
      }

      targetY = Math.min(targetY, Math.max(0, scrollRoot.scrollHeight - scrollRoot.clientHeight))
      const distance = targetY - currentY
      if (Math.abs(distance) < 1) {
        window.scrollTo({ top: targetY, behavior: 'instant' })
        writtenY = window.scrollY
        frame = 0
        return
      }

      const elapsed = Math.min(42, Math.max(1, time - lastTime))
      const step = distance * (1 - Math.exp(-elapsed / 47))
      lastTime = time
      window.scrollTo({ top: currentY + (Math.abs(step) < 1 ? Math.sign(step) : step), behavior: 'instant' })
      writtenY = window.scrollY
      frame = writtenY === currentY ? 0 : requestAnimationFrame(tick)
    }

    function onWheel(event) {
      if (motion.matches || event.defaultPrevented || !event.cancelable || event.ctrlKey || event.metaKey ||
          event.shiftKey || event.altKey || !event.deltaY || Math.abs(event.deltaX) >= Math.abs(event.deltaY) ||
          usesNativeWheel(event.target)) {
        cancel()
        return
      }

      const y = window.scrollY
      const max = Math.max(0, scrollRoot.scrollHeight - scrollRoot.clientHeight)
      const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? 16
        : event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? scrollRoot.clientHeight
        : 1
      const delta = event.deltaY * unit
      const continues = frame && Math.sign(targetY - y) === Math.sign(delta)
      const next = Math.max(0, Math.min(max, (continues ? targetY : y) + delta))
      if (next === y) return

      event.preventDefault()
      targetY = next
      if (!frame) {
        writtenY = y
        lastTime = performance.now()
        frame = requestAnimationFrame(tick)
      }
    }

    function cancelOnExternalScroll() {
      if (frame && Math.abs(window.scrollY - writtenY) > 1) cancel()
    }

    function syncMotion() {
      cancel()
      if (motion.matches) window.removeEventListener('wheel', onWheel)
      else window.addEventListener('wheel', onWheel, { passive: false })
    }

    syncMotion()
    window.addEventListener('scroll', cancelOnExternalScroll, { passive: true })
    window.addEventListener('touchstart', cancel, { passive: true, capture: true })
    window.addEventListener('pointerdown', cancel, { passive: true, capture: true })
    window.addEventListener('keydown', cancel, true)
    window.addEventListener('click', cancel, true)
    window.addEventListener('hashchange', cancel)
    window.addEventListener('pagehide', cancel)
    document.addEventListener('visibilitychange', cancel)
    motion.addEventListener('change', syncMotion)
    return () => {
      cancel()
      window.removeEventListener('wheel', onWheel)
      window.removeEventListener('scroll', cancelOnExternalScroll)
      window.removeEventListener('touchstart', cancel, true)
      window.removeEventListener('pointerdown', cancel, true)
      window.removeEventListener('keydown', cancel, true)
      window.removeEventListener('click', cancel, true)
      window.removeEventListener('hashchange', cancel)
      window.removeEventListener('pagehide', cancel)
      document.removeEventListener('visibilitychange', cancel)
      motion.removeEventListener('change', syncMotion)
    }
  }, [])

  return null
}
