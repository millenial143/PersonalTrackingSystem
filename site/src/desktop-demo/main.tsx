import { createRoot } from 'react-dom/client'
import { App } from '../../../apps/desktop/src/App'
import { initializeAppearance, isDesignTheme, saveDesignTheme } from '../../../apps/desktop/src/appearance'
import '../../../apps/desktop/src/global.css'

if (window.parent === window) {
  location.replace('./')
} else {
  initializeAppearance()
  const html = document.documentElement
  function reportTheme() {
    window.parent.postMessage({ type: 'pts-demo:appearance', theme: html.dataset.designTheme }, location.origin)
  }

  window.addEventListener('message', event => {
    if (event.origin !== location.origin || event.source !== window.parent) return
    if (event.data?.type === 'pts-demo:theme' && isDesignTheme(event.data.theme)) {
      saveDesignTheme(event.data.theme)
    } else if (event.data?.type === 'pts-demo:appearance') {
      reportTheme()
    }
  })

  new MutationObserver(reportTheme).observe(html, { attributes: true, attributeFilter: ['data-design-theme'] })
  createRoot(document.getElementById('root')!).render(<App />)
  reportTheme()
}
