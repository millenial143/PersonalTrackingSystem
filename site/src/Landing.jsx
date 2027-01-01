import { useState } from 'react'
import { Diagram } from './Diagram'
import { GpuDemo, GpuSection } from './GpuDemo'
import { Features } from './Features'
import { ThemeDemo } from './ThemeDemo'
import { CrystalArt, CrystalHero } from './CrystalHero'
import { backgrounds, LandingBackground } from './LandingBackground'
import { nodes } from './architecture'
import './landing.css'

export function Landing() {
  const [background, setBackground] = useState('contours-ice')

  return (
    <main className="landing landing-preview">
      <LandingBackground mode={background} />
      <div className="crystal-screen">
        <CrystalArt />
        <div className="frame crystal-frame">
          <nav className="mast" aria-label="Основная навигация">
            <b>PTS</b>
            <div className="mast-actions">
              <label className="background-option">Фон
                <select value={background} onChange={event => setBackground(event.target.value)}>
                  {backgrounds.map(([mode, label]) => <option key={mode} value={mode}>{label}</option>)}
                </select>
              </label>
              <a href="#/docs/sync">Документация</a>
            </div>
          </nav>
          <CrystalHero />
        </div>
      </div>
      <div className="frame landing-sections">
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
