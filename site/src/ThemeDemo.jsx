import { useState } from 'react'
import './theme-demo.css'

const demoUrl = './desktop-demo.html'

export function ThemeDemo() {
  const [session, setSession] = useState(0)

  return (
    <section className="theme-demo" aria-labelledby="theme-demo-title">
      <header className="theme-demo-intro">
        <h2 id="theme-demo-title">Попробуйте Desktop</h2>
        <p>Откройте проект, создайте пробную задачу и смените тему в настройках приложения.</p>
      </header>
      <div className="theme-demo-actions">
        {session === 0
          ? <button type="button" onClick={() => setSession(1)}>Запустить демо</button>
          : <button type="button" onClick={() => setSession(value => value + 1)}>Сбросить демо</button>}
        <a href={demoUrl} target="_blank" rel="noopener">Открыть в отдельной вкладке ↗</a>
      </div>
      {session > 0 && (
        <div className="theme-demo-viewport" tabIndex={0} role="region" aria-label="Демонстрация Desktop">
          <iframe key={session} src={demoUrl} title="Desktop с пробными задачами" />
        </div>
      )}
    </section>
  )
}
