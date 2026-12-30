import { useState } from 'react'
import './features.css'

const features = [
  ['Свой сервер', 'Разверните синхронизацию, распознавание речи и модель на своей инфраструктуре. Сервисы могут работать на одном сервере или на разных.', 'Инструкция по развёртыванию', 'docs/DEPLOYMENT_QUICKSTART.md'],
  ['Задачи в SQLite', 'Задачи и дерево проектов хранятся в переносимой локальной базе. Откройте другую базу или сохраните согласованную копию из настроек.', 'Локальные данные', 'README.md'],
  ['Модульный AGENTS.md', 'Задайте общие инструкции и дополняйте их правилами проекта. PTS обновляет только свой блок, сохраняя ваш текст.', 'Инструкции для агентов', 'README.md'],
  ['Доступ агента через MCP', 'Выберите проекты и права для отдельного профиля агента. Доступ можно отключить в настройках приложения.', 'Подключение агента', 'README.md#подключение-агента-через-mcp'],
  ['Голосовой дневник', 'Надиктуйте запись на Android и отправьте её на сервер. Распознанный текст проходит обработку перед сохранением в дневник.', 'Руководство Android', 'apps/mobile/README.md'],
  ['Настраиваемая обработка', 'Настройте подключение к сервисам речи и языковой модели, а также инструкции обработки записей.', 'Обработка записей', 'docs/RECORDING_PROCESSING.md'],
]
const layouts = [
  ['Обзор', 'От своего сервера до голосового дневника', [0,1,2,3,4,5]],
  ['Контроль данных', 'Развёртывание под вашим контролем', [0,1,3,2,5,4]],
  ['Для работы с агентом', 'Правила проекта и доступ к задачам', [2,3,1,0,4,5]],
  ['Путь записи', 'От голоса до записи в дневнике', [4,5,0,1,2,3]],
  ['Справочник', 'Возможности по разделам', [1,0,2,3,4,5]],
  ['Три сценария', 'Данные, агенты и голосовые записи', [0,1,2,3,4,5]],
  ['Подробности', 'Что можно настроить', [5,0,2,3,1,4]],
  ['Развёртывание', 'С чего начать настройку PTS', [0,5,1,4,2,3]],
  ['Рабочий набор', 'Задачи рядом с проектом и агентом', [1,2,3,0,4,5]],
  ['Дневник', 'Надиктуйте запись и настройте обработку', [4,5,0,1,2,3]],
]
const repo = 'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/'

function Feature({ index }) {
  const [name, description, link, path] = features[index]
  return <article className="feature-item"><h3>{name}</h3><p>{description}</p><a href={repo + path}>{link} ↗</a></article>
}

export function Features() {
  const [variant, choose] = useState(0)
  const [, title, order] = layouts[variant]
  return (
    <section className={'feature-section feature-layout-' + variant} aria-labelledby="features-title">
      <header className="feature-header">
        <h2 id="features-title">Возможности PTS</h2>
        <label>Вариант оформления <select value={variant} onChange={event => choose(Number(event.target.value))}>
          {layouts.map(([label], i) => <option key={label} value={i}>{i + 1}. {label}</option>)}
        </select></label>
      </header>
      <p className="feature-intro">{title}</p>
      {variant === 6 ? (
        <div className="feature-list">{order.map(index => {
          const [name, description, link, path] = features[index]
          return <details key={name}><summary>{name}</summary><p>{description}</p><a href={repo + path}>{link} ↗</a></details>
        })}</div>
      ) : variant === 5 ? (
        <div className="feature-list">{['Данные', 'Агенты', 'Записи'].map((name, i) => <section key={name}><h3>{name}</h3>{order.slice(2*i, 2*i+2).map(index => <Feature key={index} index={index} />)}</section>)}</div>
      ) : (
        <div className="feature-list">{order.map(index => <Feature key={index} index={index} />)}</div>
      )}
    </section>
  )
}
