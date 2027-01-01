import './crystal-hero.css'

const crystals = new URL('./assets/hero-crystals.webp', import.meta.url).href

const capabilities = [
  ['Развёртывание на своём железе', 'Настройте контейнеры скриптом и смотрите их логи в Dozzle.'],
  ['Работа с агентами', 'Подключайте агентов через MCP и задавайте правила в модульном AGENTS.md.'],
  ['Голосовой дневник в Obsidian', 'Настройте обработку голосовых записей в Desktop.'],
  ['Всегда с вами', 'Отправляйте голосовые записи из приложения для Android.'],
]

export function CrystalArt() {
  return (
    <div className="crystal-art" aria-hidden="true">
      <img className="crystal-art-left" src={crystals} alt="" width={1672} height={941} />
      <img className="crystal-art-right" src={crystals} alt="" width={1672} height={941} />
    </div>
  )
}

export function CrystalHero() {
  return (
    <header className="crystal-hero">
      <div className="crystal-intro">
        <h1>Personal <br />Tracking System<span>.</span></h1>
        <p>Трекер задач и заметок на вашем сервере</p>
      </div>
      <ul className="crystal-capabilities">
        {capabilities.map(([title, detail]) => <li key={title}>
          <strong>{title}</strong>
          <span>{detail}</span>
        </li>)}
      </ul>
    </header>
  )
}
