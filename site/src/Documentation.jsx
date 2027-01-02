import { useLayoutEffect } from 'react'
import { ArrowLeft, ArrowUpRight, Layers3 } from 'lucide-react'
import documents from 'virtual:pts-guide'
import { docsHref, serviceSections } from './docs-routes'
import './landing.css'
import './editions.css'
import './documentation.css'

const source = 'https://github.com/millenial143/PersonalTrackingSystem/blob/develop/'
const headings = documents.flatMap(document => document.headings)
const sectionIds = new Set(headings.map(heading => heading.id))

export default function Documentation({ hash }) {
  const section = hash.slice(7).replace(/\/$/, '') || 'overview'
  const alias = Object.hasOwn(serviceSections, section) ? serviceSections[section] : null
  const requested = sectionIds.has(section) ? section : alias
  const current = requested ?? 'overview'

  useLayoutEffect(() => {
    const heading = document.getElementById(docsHref(current).slice(1))
    heading?.focus({ preventScroll: true })
    if (!requested || hash === '#/docs' || hash === '#/docs/') {
      window.scrollTo(0, 0)
    } else {
      heading?.scrollIntoView()
    }
  }, [current, hash, requested])

  return (
    <div className="edition docs-page">
      <header className="edition-top">
        <div className="edition-width edition-top-inner">
          <a className="edition-brand" href="#/"><Layers3 aria-hidden="true" size={22} /> PTS</a>
          <div className="edition-utilities"><a href="#/"><ArrowLeft aria-hidden="true" size={15} /> На главную</a></div>
        </div>
      </header>
      <div className="edition-width docs-layout">
        <nav className="docs-toc" aria-label="Оглавление">
          <details open>
            <summary>Оглавление</summary>
            <ol>
              {documents.map(({ headings: [chapter, ...sections] }) => {
                const chapterIsCurrent = chapter.id === current || sections.some(heading => heading.id === current)
                return (
                  <li key={chapter.id}>
                    <a href={docsHref(chapter.id)} aria-current={chapter.id === current ? 'location' : undefined}>
                      {chapter.title}
                    </a>
                    {chapterIsCurrent && sections.length > 0 && (
                      <ol>
                        {sections.filter(heading => heading.level === 3 || heading.id === current).map(heading => (
                          <li key={heading.id}>
                            <a href={docsHref(heading.id)} aria-current={heading.id === current ? 'location' : undefined}>
                              {heading.title}
                            </a>
                          </li>
                        ))}
                      </ol>
                    )}
                  </li>
                )
              })}
            </ol>
          </details>
        </nav>
        <main className="docs-main">
          <h1>Документация PTS</h1>
          {!requested && <p role="status">Раздел по этой ссылке не найден. Начните с обзора или выберите раздел в оглавлении.</p>}
          {documents.map(({ file, headings, html }) => (
            <section key={file} className="docs-chapter" aria-labelledby={docsHref(headings[0].id).slice(1)}>
              <div dangerouslySetInnerHTML={{ __html: html }} />
              <a className="docs-source" href={source + file} aria-label={'Исходник главы «' + headings[0].title + '»'}>
                Исходник главы <ArrowUpRight aria-hidden="true" size={14} />
              </a>
            </section>
          ))}
        </main>
      </div>
    </div>
  )
}
