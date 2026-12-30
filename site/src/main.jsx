import { useSyncExternalStore } from 'react'
import { createRoot } from 'react-dom/client'
import { Article, Landing } from './Landing'

function subscribe(onChange) {
  window.addEventListener('hashchange', onChange)
  return () => window.removeEventListener('hashchange', onChange)
}

function App() {
  const hash = useSyncExternalStore(subscribe, () => location.hash)
  if (hash.startsWith('#/docs/')) return <Article id={hash.slice(7)} />
  return <Landing />
}

createRoot(document.getElementById('root')).render(<App />)
