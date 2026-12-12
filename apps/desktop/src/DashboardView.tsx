import { useEffect, useMemo, useRef } from 'react';
import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query';
import { getDashboard, normalizeError } from './bridge';
import type { DashboardQuery, DashboardSection, ProjectView, TaskStatus, TaskView } from '../../../packages/contracts';
import styles from './App.module.css';
import { UserTaskBadge } from './userTask';
import { useTaskPageSize } from './TaskDisplaySettings';
import { taskCategory } from './taskActivity';

export type Overview = 'today' | 'upcoming' | 'all';
export const overviewNames: Record<Overview, string> = { today: 'Сегодня', upcoming: 'Предстоящие', all: 'Все задачи' };
export type OverviewFilters = { done: boolean; canceled: boolean; archived: boolean };
const sectionNames: Record<string, string> = { overdue: 'Просрочен срок', due_today: 'Срок сегодня', planned: 'Запланировано на сегодня или раньше', doing: 'В работе', all: 'Все задачи' };
const statusNames: Record<TaskStatus, string> = { todo: 'Нужно сделать', doing: 'В работе', waiting: 'Ожидание', done: 'Готово', canceled: 'Отменено' };
export function calendarDay(now: Date, timezone: string): string {
  const parts = new Intl.DateTimeFormat('en-CA', { timeZone: timezone, year: 'numeric', month: '2-digit', day: '2-digit' }).formatToParts(now);
  return ['year', 'month', 'day'].map(part => parts.find(item => item.type === part)?.value).join('-');
}
function displayDay(day: string): string { return new Intl.DateTimeFormat('ru-RU', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' }).format(new Date(`${day}T12:00:00Z`)); }

export function DashboardView({ view, filters, onFilters, projects, timezone, disabled, onOpen, onToggle }: {
  view: Overview; filters: OverviewFilters; onFilters: (filters: OverviewFilters) => void; projects: ProjectView[]; timezone: string; disabled: boolean;
  onOpen: (task: TaskView) => void; onToggle: (task: TaskView) => void;
}) {
  const client = useQueryClient();
  const pageSize = useTaskPageSize('dashboard');
  const recoveredCursors = useRef(new Set<string>());
  const statuses: TaskStatus[] = ['todo', 'doing', 'waiting', ...(filters.done ? ['done' as const] : []), ...(filters.canceled ? ['canceled' as const] : [])];
  const request: DashboardQuery = { view, timezone, limit: pageSize, ...(view === 'all' ? { include_archived: filters.archived, filters: { include_done: true, statuses } } : {}) };
  const queryKey = ['dashboard', request];
  const query = useInfiniteQuery({ queryKey, queryFn: ({ pageParam }) => getDashboard({ ...request, ...(pageParam ? { cursor: pageParam } : {}) }), initialPageParam: undefined as string | undefined, getNextPageParam: page => page.next_cursor ?? undefined, refetchInterval: 2000, refetchIntervalInBackground: false });
  useEffect(() => {
    if (query.error && normalizeError(query.error).code === 'CURSOR_EXPIRED') {
      const cursor = JSON.stringify([request, query.data?.pages.at(-1)?.next_cursor ?? '<initial>']);
      if (recoveredCursors.current.has(cursor)) return;
      recoveredCursors.current.add(cursor);
      void client.resetQueries({ queryKey: ['dashboard'] });
    }
  }, [query.error, query.data, request, client]);
  const sections = useMemo(() => {
    const merged = new Map<string, DashboardSection>();
    const seen = new Set<string>();
    for (const page of query.data?.pages ?? []) for (const section of page.sections) {
      const target = merged.get(section.key) ?? { ...section, tasks: [] };
      for (const task of section.tasks) {
        const key = `${task.task.project_id}:${task.task.id}`;
        if (!seen.has(key)) { target.tasks.push(task); seen.add(key); }
      }
      merged.set(section.key, target);
    }
    return [...merged.values()];
  }, [query.data]);
  const diagnostics = [...new Map((query.data?.pages.flatMap(page => page.diagnostics) ?? []).map(item => [`${item.path}:${item.code}:${item.message}`, item])).values()];
  const partial = query.data?.pages.some(page => page.partial);
  const today = calendarDay(new Date(), timezone);
  return <div className={styles.dashboard}>
    {view === 'all' && <fieldset className={styles.dashboardFilters}><legend>Показывать дополнительно</legend>
      {([['done', 'Завершённые'], ['canceled', 'Отменённые'], ['archived', 'Архивные проекты']] as const).map(([key, title]) => <label key={key}><input type="checkbox" checked={filters[key]} disabled={disabled} onChange={event => onFilters({ ...filters, [key]: event.target.checked })} />{title}</label>)}
    </fieldset>}
    {query.isPending && <p role="status" className={styles.loading}>Загружаем общий список…</p>}
    {query.error && <div role="alert" className={styles.error}><strong>Не удалось обновить общий список</strong><p>{normalizeError(query.error).message}</p><button className={styles.textButton} type="button" onClick={() => void client.resetQueries({ queryKey: ['dashboard'] })}>Повторить загрузку</button></div>}
    {partial && <p className={styles.warning} role="status">Показана доступная часть задач. Некоторые проекты или файлы сейчас недоступны.</p>}
    {!query.isPending && !query.error && !partial && sections.length === 0 && <div className={styles.empty}><h3>{view === 'today' ? 'На сегодня задач нет' : view === 'upcoming' ? 'Нет задач на ближайшие 30 дней' : 'Пока нет задач'}</h3><p>Добавьте задачу выше или выберите проект слева.</p></div>}
    {sections.map(section => <section key={section.key} className={styles.dashboardSection} aria-label={sectionNames[section.key] ?? displayDay(section.key)}>
      <div className={styles.sectionHeading}><h2>{sectionNames[section.key] ?? displayDay(section.key)}</h2><span className={styles.count}>{section.count}</span></div>
      <ul className={styles.tasks}>
        {section.tasks.map(item => {
          const task = item.task;
          const owner = projects.find(project => project.project_id === task.project_id);
          const completed = task.status === 'done' || task.status === 'canceled';
          const writable = owner?.availability === 'available' && !owner.project?.archived_at && item.availability === 'available';
          return <li key={`${task.project_id}:${task.id}`} className={`${styles.taskRow} ${styles.dashboardRow} ${completed ? styles.taskDone : ''}`} onClick={event => { if (!disabled && !(event.target as HTMLElement).closest('button,input,a,select,textarea')) onOpen(item); }}>
            <input type="checkbox" aria-label={`${completed ? 'Вернуть в работу' : 'Завершить'}: ${task.title}`} checked={completed} disabled={disabled || !writable} onChange={() => onToggle(item)} />
            <div className={styles.dashboardTaskBody}><button id={`task-open-${task.id}`} type="button" className={`${styles.taskTitle} ${styles.cardTaskLink}`} disabled={disabled} onClick={() => onOpen(item)}>{task.title}{' '}<UserTaskBadge task={task} /></button>
              <div className={styles.dashboardMeta}><span>{owner?.name ?? 'Проект недоступен'}{owner?.project?.archived_at ? ' · Архив' : ''}</span>
                {task.planned_on && <span>{task.planned_on < today ? 'Было запланировано на' : 'План'} {displayDay(task.planned_on)}</span>}
                {task.due && <span>Срок: {task.due.kind === 'date' ? displayDay(task.due.date) : new Intl.DateTimeFormat('ru-RU', { dateStyle: 'medium', timeStyle: 'short', timeZone: timezone }).format(new Date(task.due.at))}</span>}
                {!writable && <span>Только чтение</span>}
              </div>
            </div><span className={styles.status}>{taskCategory(task) === 'idea' ? `Идея · ${statusNames[task.status]}` : taskCategory(task) === 'inactive' ? `Неактивная · ${statusNames[task.status]}` : statusNames[task.status]}</span>
          </li>;
        })}
      </ul>
    </section>)}
    {query.hasNextPage && <button type="button" className={styles.secondary} disabled={query.isFetchingNextPage} onClick={() => void query.fetchNextPage()}>{query.isFetchingNextPage ? 'Загружаем…' : 'Загрузить следующие задачи'}</button>}
    {diagnostics.length > 0 && <details className={styles.warning}><summary>Проблемы файлов ({diagnostics.length})</summary><ul className={styles.diagnostics}>{diagnostics.map(item => <li key={`${item.path}:${item.code}:${item.message}`}><code>{item.path}</code><p>{item.message}</p></li>)}</ul></details>}
  </div>;
}
