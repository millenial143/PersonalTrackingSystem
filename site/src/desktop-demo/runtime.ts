import type { ProjectView, Task, TaskView } from '../../../apps/desktop/src/contracts'

const personal = '10000000-0000-4000-8000-000000000001'
const work = '10000000-0000-4000-8000-000000000002'
const now = () => new Date().toISOString()
const day = () => new Date().toLocaleDateString('sv-SE')
const projects: ProjectView[] = [[personal, 'Личное'], [work, 'Лендинг']].map(([id, name]) => ({
  project_id: id, name, canonical_path: '/demo/' + name, availability: 'available', etag: id, diagnostics: [],
  project: { schema_version: 1, id, name, description: '', created_at: now(), updated_at: now(), archived_at: null, revision: 1 },
}))
const asView = (task: Task): TaskView => ({ task, etag: String(task.revision), availability: 'available', committed: true, index_pending: false })
function create(project: string, title: string, extra: Partial<Task> = {}): TaskView {
  return asView({
    schema_version: 2, id: crypto.randomUUID(), project_id: project, title, description: '', outcome: '', status: 'todo',
    priority: 'none', planned_on: null, due: null, parent_task_id: null, tags: [], checklist: [], file_links: [],
    source: null, created_at: now(), updated_at: now(), completed_at: null, deleted_at: null, revision: 1, extensions: {},
    ...extra,
  })
}
let tasks = [
  create(personal, 'Разобрать заметки за неделю', { planned_on: day(), description: 'Выбрать идеи, которые стоит превратить в задачи.' }),
  create(work, 'Проверить главную страницу', { status: 'doing', description: 'Посмотреть схему и проверить ссылки на документацию.' }),
  create(work, 'Подготовить черновик следующих изменений'),
]
let order = 0

interface Params {
  project_id?: string; project_ids?: string[]; task_id?: string; target_task_id?: string; target_project_id?: string;
  placement?: string; title?: string; view?: string; patch?: Partial<Task>;
  filters?: { include_done?: boolean; statuses?: string[] };
}
function find(params: Params) {
  const result = tasks.find(view => view.task.id === params.task_id && view.task.project_id === params.project_id)
  if (!result) throw new Error('Пробная задача не найдена')
  return result
}
function request(method: string | undefined, params: Params) {
  switch (method) {
    case 'database.get': return { context: 'browser-demo', database_id: 'browser-demo', available: true, path: 'Демо в браузере', schema_version: 1, message: null }
    case 'dashboard.get': {
      const shown = tasks.filter(({task}) => (!params.project_ids || params.project_ids.includes(task.project_id))
        && (params.filters?.statuses ? params.filters.statuses.includes(task.status) : params.filters?.include_done || task.status !== 'done'))
      const groups = new Map<string, TaskView[]>()
      for (const view of shown) {
        const { task } = view
        const key = params.view === 'today'
          ? task.status === 'doing' ? 'doing' : task.planned_on && task.planned_on <= day() ? 'planned' : null
          : params.view === 'upcoming' ? task.planned_on : 'all'
        if (key) groups.set(key, [...(groups.get(key) ?? []), view])
      }
      const sections = [...groups].map(([key, tasks]) => ({ key, tasks, count: tasks.length }))
      return { sections, diagnostics: [], next_cursor: null, partial: false, total: sections.reduce((total, section) => total + section.count, 0) }
    }
    case 'tasks.list': return { tasks: tasks.filter(({task}) => task.project_id === params.project_id), diagnostics: [], next_cursor: null, order_etag: String(order) }
    case 'tasks.get': return find(params)
    case 'tasks.create': {
      const { project_id, title, ...fields } = params
      if (!project_id || !title?.trim()) throw new Error('Укажите название задачи')
      const picked = fields as Partial<Task>
      const view = create(project_id, title.trim(), { parent_task_id: picked.parent_task_id ?? null, description: picked.description ?? '', status: picked.status ?? 'todo' })
      tasks.push(view)
      order++
      return view
    }
    case 'tasks.update':
    case 'tasks.move':
    case 'tasks.delete': {
      const prior = find(params)
      const task = { ...prior.task, ...params.patch, updated_at: now(), revision: prior.task.revision + 1 }
      if (params.patch?.status) task.completed_at = task.status === 'done' ? now() : null
      if (method === 'tasks.move' && params.target_project_id) {
        task.project_id = params.target_project_id
        task.parent_task_id = null
      }
      const view = asView(task)
      tasks = method === 'tasks.delete' ? tasks.filter(item => item !== prior) : tasks.map(item => item === prior ? view : item)
      order++
      return view
    }
    case 'tasks.reorder': {
      const item = find(params)
      if (item.task.id === params.target_task_id) return { order_etag: String(order), project_id: params.project_id }
      const next = tasks.filter(view => view !== item)
      const target = next.findIndex(view => view.task.id === params.target_task_id)
      if (target < 0) throw new Error('Соседняя задача не найдена')
      next.splice(target + Number(params.placement === 'after'), 0, item)
      tasks = next
      return { order_etag: String(++order), project_id: params.project_id }
    }
    default: throw new Error('Эта функция доступна в установленном PTS Desktop')
  }
}

export const isTauri = () => true
export const getCurrentWebview = () => ({ listen: async () => () => {}, onDragDropEvent: async () => () => {} })
export const getCurrentWindow = () => ({ onCloseRequested: async () => () => {}, destroy: async () => {} })
export async function invoke<T>(command: string, args: { method?: string; params?: Params } = {}): Promise<T> {
  let result: unknown
  switch (command) {
    case 'tracker_request': result = request(args.method, args.params ?? {}); break
    case 'tracker_bootstrap': result = { projects, personal_project_id: personal }; break
    case 'desktop_appearance': result = { theme: 'default', color_scheme: 'system', colors: {}, warning: null, font_family: null, monospace_font_family: null }; break
    case 'desktop_tray_available':
    case 'take_tray_quit_request': result = false; break
    case 'project_activation':
    case 'choose_project_folder':
    case 'choose_database_file':
    case 'choose_diary_transcript':
    case 'set_tray_exit_ready': result = null; break
    case 'sync_request':
      if (args.method !== 'automatic') throw new Error('В демо синхронизация отключена')
      result = {}; break
    default: throw new Error('Эта функция доступна в установленном PTS Desktop')
  }
  return structuredClone(result) as T
}
