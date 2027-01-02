import { useEffect, useRef, useState } from 'react'
import { isDesignTheme, readDesignTheme } from '../../apps/desktop/src/appearance'
import './theme-demo.css'

const themes = [
  ['classic', 'Классика'],
  ['redesign', 'Орбита'],
  ['console', 'Афиша'],
]

export function ThemeDemo() {
  const [session, setSession] = useState(0)
  const [theme, setTheme] = useState(readDesignTheme)
  const [readySession, setReadySession] = useState(-1)
  const frame = useRef(null)
  const viewport = useRef(null)
  const initialScroll = useRef(false)

  useEffect(() => {
    function receive(event) {
      if (event.origin !== location.origin || event.source !== frame.current?.contentWindow) return
      if (event.data?.type !== 'pts-demo:appearance' || !isDesignTheme(event.data.theme)) return
      setTheme(event.data.theme)
      setReadySession(session)
      const panel = viewport.current
      if (!initialScroll.current && panel && panel.clientWidth < 620 && panel.scrollLeft === 0) {
        panel.scrollLeft = 218
      }
      initialScroll.current = true
    }
    window.addEventListener('message', receive)
    return () => window.removeEventListener('message', receive)
  }, [session])

  function choose(next) {
    frame.current?.contentWindow?.postMessage({ type: 'pts-demo:theme', theme: next }, location.origin)
  }

  return (
    <section className="theme-demo" aria-labelledby="theme-demo-title">
      <header className="theme-demo-intro">
        <h2 id="theme-demo-title">Попробуйте Desktop</h2>
        <p>Откройте проект, создайте пробную задачу и посмотрите, как меняется приложение в разных темах.</p>
      </header>
      <div className="theme-demo-actions">
        <div className="theme-demo-picker" role="group" aria-label="Тема оформления">
          {themes.map(([id, name]) => (
            <button key={id} type="button" aria-pressed={theme === id}
              disabled={readySession !== session} onClick={() => choose(id)}>{name}</button>
          ))}
        </div>
        <a href="./desktop-demo.html" target="_blank" rel="noopener">Открыть Desktop в отдельной вкладке</a>
        <button type="button" onClick={() => setSession(value => value + 1)}>Сбросить демо</button>
      </div>
      <p className="edition-scroll-help">Прокрутите окно влево, чтобы открыть проекты, и вправо, чтобы увидеть рабочую область целиком.</p>
      <div className="theme-demo-viewport" ref={viewport} tabIndex={0} role="region" aria-label="Демонстрация Desktop">
        {readySession !== session && <p className="theme-demo-loading" role="status">Загружается Desktop… Если окно долго не открывается, используйте сброс или отдельную вкладку.</p>}
        <iframe key={session} ref={frame} loading="lazy" src="./desktop-demo.html" title="Desktop с пробными задачами"
          onLoad={() => frame.current?.contentWindow?.postMessage({ type: 'pts-demo:appearance' }, location.origin)} />
      </div>
    </section>
  )
}
