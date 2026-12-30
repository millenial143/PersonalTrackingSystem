import { createRoot } from 'react-dom/client'
import { App } from '../../../apps/desktop/src/App'
import { initializeAppearance } from '../../../apps/desktop/src/appearance'
import '../../../apps/desktop/src/global.css'

initializeAppearance()
createRoot(document.getElementById('root')!).render(<App />)
