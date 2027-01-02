import { ArrowDown, ArrowUpRight, Layers3 } from 'lucide-react'
import { PhysicsField } from './PhysicsField'
import { GalleryScroll } from './GalleryScroll'
import { Diagram } from './Diagram'
import { GpuDemo, GpuSection } from './GpuDemo'
import { Feature } from './Features'
import { ThemeDemo } from './ThemeDemo'
import { nodes } from './architecture'
import './landing.css'
import './editions.css'
import './edition-demo-palette.css'

const sections = ['architecture', 'agents', 'optics', 'dozzle', 'gpu', 'desktop']
const guide = 'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/README.md'

function Section({ id }) {
  return (
    <div className={`edition-section edition-section-${id}`} id={id}>
      <div className="edition-width">
        {id === 'architecture' ? <Diagram stableFrame /> : id === 'desktop' ? <ThemeDemo /> : id === 'gpu' ? (
          <GpuSection><div className="gpu-preview"><GpuDemo concept={5} /></div></GpuSection>
        ) : <Feature id={id} optionalRulesOff />}
      </div>
    </div>
  )
}

const galleryCapabilities = [
  ['Развёртывание на своём железе', 'Настройте контейнеры скриптом и смотрите их логи в Dozzle.', 'architecture'],
  ['Работа с агентами', 'Подключайте агентов через MCP и задавайте правила в модульном AGENTS.md.', 'agents'],
  ['Голосовой дневник в Obsidian', 'Настройте обработку голосовых записей в Desktop.', 'optics'],
  ['Всегда с вами', 'Отправляйте голосовые записи из приложения для Android.', 'architecture', true],
]

function launchAndroidJourney(event) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return
  window.dispatchEvent(new Event('pts:gallery-android-journey'))
}

function GalleryCapabilities() {
  return (
    <nav className="gallery-capabilities" aria-label="Возможности PTS">
      {galleryCapabilities.map(([title, detail, anchor, android]) => (
        <a key={title} href={'#' + anchor} onClick={android ? launchAndroidJourney : undefined}>
          <strong>{title}</strong>
          <span>{detail}</span>
        </a>
      ))}
    </nav>
  )
}

function Hero() {
  return (
    <header className="edition-hero edition-hero-gallery">
      <div className="edition-width edition-hero-layout">
        <h1><span>Personal</span>{' '}<span>Tracking System</span></h1>
        <div className="edition-intro">
          <p>Трекер задач и заметок, который можно развернуть на своём&nbsp;сервере.</p>
          <a className="edition-primary" href="#desktop">Попробовать Desktop <ArrowDown aria-hidden="true" size={18} /></a>
        </div>
        <GalleryCapabilities />
      </div>
    </header>
  )
}

export function Landing() {
  return (
    <div className="landing edition edition-gallery">
      <PhysicsField />
      <GalleryScroll />
      <div className="edition-top">
        <div className="edition-width edition-top-inner">
          <a className="edition-brand" href="./"><Layers3 aria-hidden="true" size={22} /> PTS</a>
          <div className="edition-utilities"><a href={guide}>Развернуть PTS</a><a href="#/docs/sync">Документация <ArrowUpRight aria-hidden="true" size={15} /></a></div>
        </div>
      </div>
      <main>
        <Hero />
        <section className="edition-chapter" id="demo" aria-label="Демонстрации PTS">
          {sections.map(id => <Section key={id} id={id} />)}
        </section>
      </main>
      <footer className="edition-footer">
        <div className="edition-width">
          <div><strong>Personal Tracking System</strong><p>Задачи и заметки на вашем сервере.</p></div>
          <a href={guide}>Развернуть PTS <ArrowUpRight aria-hidden="true" size={16} /></a>
          <a href="#/docs/sync">Документация <ArrowUpRight aria-hidden="true" size={16} /></a>
          <a href="https://github.com/millenial143/PersonalTrackingSystem">Репозиторий <ArrowUpRight aria-hidden="true" size={16} /></a>
        </div>
      </footer>
    </div>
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
