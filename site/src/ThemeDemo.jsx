import { useState } from 'react'
import afisha from '../../apps/desktop/src/assets/afisha-streetcar.webp'
import './theme-demo.css'

const themes = [
  ['classic', 'Классика', 'Зелёные акценты и компактный список задач.'],
  ['orbit', 'Орбита', 'Лавандовые акценты и крупная дата в повестке.'],
  ['afisha', 'Афиша', 'Янтарные акценты и иллюстрации над повесткой.'],
]

const sampleTasks = [
  { id: 'release', title: 'Проверить сборку перед выпуском', detail: 'Открыть десктоп и проверить сценарий синхронизации.', project: 'Приложение', time: '10:00' },
  { id: 'record', title: 'Разобрать голосовые записи', detail: 'Проверить, в какие проекты попали задачи с Android.', project: 'Личное', time: '14:30' },
  { id: 'brief', title: 'Обновить правила для агента', detail: 'Добавить команду проверки в модуль AGENTS.md.', project: 'Приложение', time: '17:00' },
]

export function ThemeDemo() {
  const [theme, setTheme] = useState('classic')
  const [project, setProject] = useState('Сегодня')
  const [selected, setSelected] = useState(null)
  const [done, setDone] = useState([])
  const tasks = sampleTasks.filter(task => project === 'Сегодня' || task.project === project)
  const current = tasks.find(task => task.id === selected)

  function toggleTask(id) {
    setDone(previous => previous.includes(id) ? previous.filter(key => key !== id) : [...previous, id])
  }

  return (
    <section className="theme-demo" aria-labelledby="theme-demo-title">
      <header className="theme-demo-intro">
        <h2 id="theme-demo-title">Попробуйте Desktop</h2>
        <p>Откройте задачу, отметьте её выполненной и сравните три темы оформления. Здесь используются пробные задачи.</p>
      </header>
      <div className="theme-demo-picker" aria-label="Тема оформления" role="group">
        {themes.map(([id, label]) => <button key={id} type="button" aria-pressed={theme === id} onClick={() => setTheme(id)}>{label}</button>)}
      </div>
      <p className="theme-demo-caption">{themes.find(([id]) => id === theme)[2]}</p>
      <div className="theme-demo-window" data-theme-preview={theme}>
        <nav className="theme-demo-sidebar" aria-label="Проекты демо">
          <strong>PTS</strong>
          {['Сегодня', 'Приложение', 'Личное'].map(label => (
            <button type="button" key={label} aria-current={project === label ? 'page' : undefined} onClick={() => { setProject(label); setSelected(null) }}>{label}</button>
          ))}
        </nav>
        <div className="theme-demo-workspace">
          {theme === 'afisha' && <img className="theme-demo-banner" src={afisha} alt="" loading="lazy" />}
          <div className="theme-demo-agenda">
            {theme === 'orbit' && <span className="theme-demo-day" aria-label="26 декабря">26</span>}
            <div className="theme-demo-agenda-copy"><h3>{project}</h3><span>26 декабря · {tasks.filter(task => done.includes(task.id)).length} из {tasks.length} выполнено</span></div>
          </div>
          <ul className="theme-demo-tasks">
            {tasks.map(task => (
              <li key={task.id}>
                <label className="theme-demo-check"><input type="checkbox" checked={done.includes(task.id)} onChange={() => toggleTask(task.id)} /><span className="theme-demo-sr">Выполнено: {task.title}</span></label>
                <button type="button" className="theme-demo-task" aria-expanded={selected === task.id} onClick={() => setSelected(selected === task.id ? null : task.id)}><span>{task.title}</span><small>{task.project} · {task.time}</small></button>
              </li>
            ))}
          </ul>
          {current && <article className="theme-demo-detail"><h4>{current.title}</h4><p>{current.detail}</p><button type="button" onClick={() => toggleTask(current.id)}>{done.includes(current.id) ? 'Вернуть в работу' : 'Отметить выполненной'}</button></article>}
        </div>
      </div>
      <a className="theme-demo-docs" href="https://github.com/millenial143/PersonalTrackingSystem/blob/develop/.impeccable/design-full.md#классика">Подробнее о темах Desktop ↗</a>
    </section>
  )
}
