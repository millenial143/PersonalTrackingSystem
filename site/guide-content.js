import { readFileSync } from 'node:fs'
import { basename, dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import MarkdownIt from 'markdown-it'
import { docsHref, serviceSections } from './src/docs-routes.js'

const guide = fileURLToPath(new URL('../docs/guide/', import.meta.url))
const chapters = [
  'overview', 'desktop', 'server', 'android', 'usage', 'settings', 'settings-desktop',
  'settings-sync', 'settings-processing', 'settings-dozzle', 'settings-android', 'maintenance',
]
const moduleId = 'virtual:pts-guide'
const resolvedId = '\0' + moduleId
const markdown = new MarkdownIt({ html: false })
const marker = /^<!-- docs-id: ([a-z0-9-]+(?:\/[a-z0-9-]+)*) -->/
const startsWithMarker = text => text.startsWith('<!-- docs-id:')

markdown.block.ruler.before('html_block', 'docs_id', (state, line, _end, silent) => {
  const text = state.src.slice(state.bMarks[line] + state.tShift[line], state.eMarks[line])
  const match = text.match(marker)
  if (!match || match[0] !== text) return false
  if (silent) return true
  const token = state.push('docs_id', '', 0)
  token.content = match[1]
  state.line = line + 1
  return true
})

markdown.renderer.rules.docs_id = () => ''

function linkSection(element, inline, id, level) {
  const title = inline.children
    .filter(child => child.type === 'text' || child.type === 'code_inline')
    .map(child => child.content).join('').trim()
  element.attrSet('id', docsHref(id).slice(1))
  element.attrSet('tabindex', '-1')
  const label = markdown.utils.escapeHtml('Ссылка на «' + title + '»')
  inline.children.push(Object.assign(new inline.constructor('html_inline', '', 0), {
    content: '<a class="docs-permalink" href="' + docsHref(id) + '" aria-label="' + label + '">#</a>',
  }))
  return { id, title, level }
}

function readChapter(chapter, index, context) {
  const path = join(guide, chapter + '.md')
  context.addWatchFile(path)
  const file = 'docs/guide/' + basename(path)
  const tokens = markdown.parse(readFileSync(path, 'utf8'), {})
  const headings = []
  const links = []
  for (const [position, token] of tokens.entries()) {
    if (token.type === 'docs_id') {
      const heading = tokens[position + 1]
      if (heading?.type !== 'heading_open') throw new Error(file + ': docs-id requires a heading: ' + token.content)
      headings.push(linkSection(heading, tokens[position + 2], token.content, Number(heading.tag[1])))
    }
    if (token.type !== 'inline') continue
    links.push(...token.children.filter(child => child.type === 'link_open').map(child => child.attrGet('href')))
    if (!startsWithMarker(token.content)) continue
    const row = tokens[position - 2]
    const cell = tokens[position - 1]
    const prefix = token.children[0]
    const match = prefix?.type === 'text' && prefix.content.match(marker)
    if (!match || row?.type !== 'tr_open' || cell?.type !== 'td_open') {
      throw new Error(file + ': invalid docs-id or table marker outside the first cell: ' + token.content)
    }
    prefix.content = prefix.content.slice(match[0].length).trimStart()
    const anchor = linkSection(row, token, match[1], 5)
    if (!anchor.title) throw new Error(file + ': empty table setting label: ' + anchor.id)
    headings.push(anchor)
  }
  if (!headings.length || headings[0].level !== 2) throw new Error(file + ': missing chapter heading with docs-id')
  if (index === 0 && headings[0].id !== 'overview') throw new Error(file + ': the first chapter must be overview')
  return { file, headings, links, html: markdown.renderer.render(tokens, markdown.options, {}) }
}

export function guideContent() {
  return {
    name: 'pts-guide-content',
    resolveId: id => id === moduleId ? resolvedId : null,
    load(id) {
      if (id !== resolvedId) return null
      const documents = chapters.map((chapter, index) => readChapter(chapter, index, this))
      const ids = new Set()
      for (const { headings, file } of documents) {
        for (const heading of headings) {
          if (ids.has(heading.id)) throw new Error(file + ': duplicate docs-id: ' + heading.id)
          ids.add(heading.id)
        }
      }
      const siteLinks = [
        ...Object.values(serviceSections), 'usage/agents', 'usage/prompts',
        'server/dozzle', 'server/shared-gpu', 'maintenance/logs',
      ]
      for (const id of siteLinks) {
        if (!ids.has(id)) throw new Error('Missing documentation section linked from the landing page: ' + id)
      }
      for (const { links, file } of documents) {
        for (const link of links) {
          if (link?.startsWith('#/docs/') && !ids.has(link.slice(7))) {
            throw new Error(file + ': unknown documentation link: ' + link)
          }
        }
      }
      return 'export default ' + JSON.stringify(documents.map(({ file, headings, html }) => ({ file, headings, html })))
    },
    configureServer(server) {
      server.watcher.add(guide)
    },
    handleHotUpdate({ file, server }) {
      if (relative(guide, dirname(file)) !== '' || !file.endsWith('.md')) return
      const module = server.moduleGraph.getModuleById(resolvedId)
      if (module) server.moduleGraph.invalidateModule(module)
      server.ws.send({ type: 'full-reload' })
      return []
    },
  }
}
