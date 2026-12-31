import { Diagram } from './Diagram'
import { GpuDemo, GpuSection } from './GpuDemo'
import { Features } from './Features'
import { ThemeDemo } from './ThemeDemo'
import { nodes } from './architecture'
import './landing.css'

function updateGlow(event) {
  if (event.pointerType !== 'mouse') return
  const panel = event.currentTarget
  const bounds = panel.getBoundingClientRect()
  panel.style.setProperty('--x', event.clientX - bounds.left + 'px')
  panel.style.setProperty('--y', event.clientY - bounds.top + 'px')
}

export function Landing() {
  return (
    <main className="landing landing-preview" onPointerMove={updateGlow}>
      <div className="frame">
        <nav className="mast" aria-label="Основная навигация"><b>PTS</b><a href="#/docs/sync">Документация</a></nav>
        <header className="hero">
          <h1>Personal <br />Tracking System<span>.</span></h1>
          <p>Хранилище задач и проектов, которое можно развернуть у себя. Планируйте дела в Desktop и отправляйте голосовые записи с Android на свой сервер.</p>
        </header>
        <Diagram />
        <GpuSection>
          <div className="gpu-preview"><GpuDemo concept={5} /></div>
        </GpuSection>
        <Features />
        <ThemeDemo />
      </div>
    </main>
  )
}

export function Article({ id }) {
  const node = nodes.find(([key]) => key === id)
  return (
    <main className="article">
      <a href="#/">← На главную</a>
      <h1>{node?.[1] ?? 'Раздел не найден'}</h1>
      {node && <>
        <p>{node[2]}</p>
        <a href={'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/' + node[3]}>Полное руководство ↗</a>
      </>}
    </main>
  )
}
