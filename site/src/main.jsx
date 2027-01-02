import { lazy, Suspense, useSyncExternalStore } from 'react'
import { createRoot } from 'react-dom/client'
import { Landing } from './Landing'

const Documentation = lazy(() => import('./Documentation'))

function subscribe(onChange) {
  window.addEventListener('hashchange', onChange)
  return () => window.removeEventListener('hashchange', onChange)
}

function App() {
  const hash = useSyncExternalStore(subscribe, () => location.hash)
  if (hash === '#/docs' || hash.startsWith('#/docs/')) {
    return <Suspense fallback={<p role="status">Загружается документация…</p>}>
      <Documentation hash={hash} />
    </Suspense>
  }
  return <Landing />
}

createRoot(document.getElementById('root')).render(<App />)
