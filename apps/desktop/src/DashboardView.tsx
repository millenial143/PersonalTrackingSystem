import { plannedDates, nearestPlannedDate, formatDate } from './plannedDates';
import { useEffect, useMemo, useRef } from 'react';
import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query';
import { getDashboard, normalizeError } from './bridge';
import type { DashboardQuery, DashboardSection, ProjectView, TaskStatus, TaskView } from '../../../packages/contracts';
import rows from './TaskRows.module.css';
import styles from './App.module.css';
import { TaskBadges } from './userTask';
import { useTaskPageSize } from './TaskDisplaySettings';
import { calendarDay, futureRecurrence, recurrenceOccurrence, useCalendarClock } from './recurrence';
import { taskCategory } from './taskActivity';

export type Overview = 'today' | 'upcoming' | 'all';
export const overviewNames: Record<Overview, string> = { today: 'Сегодня', upcoming: 'Предстоящие', all: 'Все задачи' };
export type OverviewFilters = { done: boolean; canceled: boolean; archived: boolean };
const sectionNames: Record<string, string> = { overdue: 'Просрочен срок', due_today: 'Срок сегодня', planned: 'Запланировано на сегодня или раньше', doing: 'В работе', all: 'Все задачи' };
const statusNames: Record<TaskStatus, string> = { todo: 'Нужно сделать', doing: 'В работе', waiting: 'Ожидание', done: 'Готово', canceled: 'Отменено' };
export { calendarDay } from './recurrence';
function displayDay(day: string): string { return formatDate(day); }

export function DashboardView({ view, filters, onFilters, projects, timezone, disabled, onOpen }: {
  view: Overview; filters: OverviewFilters; onFilters: (filters: OverviewFilters) => void; projects: ProjectView[]; timezone: string; disabled: boolean;
  onOpen: (task: TaskView) => void;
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
  const now = useCalendarClock();
  const sections = useMemo(() => {
    const merged = new Map<string, DashboardSection>();
    const seen = new Set<string>();
    for (const page of query.data?.pages ?? []) for (const section of page.sections) {
      const target = merged.get(section.key) ?? { ...section, tasks: [] };
      for (const task of section.tasks) {
        const key = `${task.task.project_id}:${task.task.id}`;
        if (seen.has(key)) continue;
        seen.add(key);
        if (recurrenceOccurrence(task.task) || (view !== 'upcoming' && futureRecurrence(task.task, now))) target.count -= 1;
        else target.tasks.push(task);
      }
      merged.set(section.key, target);
    }
    return [...merged.values()].filter(section => section.tasks.length);
  }, [query.data, view, now]);
  const diagnostics = [...new Map((query.data?.pages.flatMap(page => page.diagnostics) ?? []).map(item => [`${item.path}:${item.code}:${item.message}`, item])).values()];
  const partial = query.data?.pages.some(page => page.partial);
  const today = calendarDay(now, timezone);
  return <div className={view === 'today' ? `${styles.dashboard} ${styles.todayDashboard}` : styles.dashboard}>
    {view === 'all' && <fieldset className={styles.dashboardFilters}><legend>Показывать дополнительно</legend>
      {([['done', 'Завершённые'], ['canceled', 'Отменённые'], ['archived', 'Архивные пространства']] as const).map(([key, title]) => <label key={key}><input type="checkbox" checked={filters[key]} disabled={disabled} onChange={event => onFilters({ ...filters, [key]: event.target.checked })} />{title}</label>)}
    </fieldset>}
    {query.isPending && <p role="status" className={styles.loading}>Загружаем общий список…</p>}
    {query.error && <div role="alert" className={styles.error}><strong>Не удалось обновить общий список</strong><p>{normalizeError(query.error).message}</p><button tabIndex={-1} className={styles.textButton} type="button" onClick={() => void client.resetQueries({ queryKey: ['dashboard'] })}>Повторить загрузку</button></div>}
    {partial && <p className={styles.warning} role="status">Показана доступная часть задач. Некоторые пространства или файлы сейчас недоступны.</p>}
    {!query.isPending && !query.error && !partial && sections.length === 0 && (view === 'today'
      ? <div className={styles.todayEmpty}><h2>На сегодня задач нет</h2><p>Назначьте задаче плановую дату, чтобы увидеть её здесь в нужный день.</p></div>
      : <div className={styles.empty}><h3>{view === 'upcoming' ? 'Нет задач на ближайшие 30 дней' : 'Пока нет задач'}</h3><p>Добавьте задачу выше или выберите пространство в меню.</p></div>)}
    {sections.map(section => <section key={section.key} className={styles.dashboardSection} aria-label={sectionNames[section.key] ?? displayDay(section.key)}>
      <div className={styles.sectionHeading}><h2 className={view === 'today' && section.key === 'overdue' ? styles.todayOverdue : undefined}>{sectionNames[section.key] ?? displayDay(section.key)}</h2><span className={styles.count}>{section.count}</span></div>
      <ul className={styles.tasks}>
        {section.tasks.map(item => {
          const task = item.task;
          const days = plannedDates(task), nearest = nearestPlannedDate(days, today);
          const owner = projects.find(project => project.project_id === task.project_id);
          const completed = task.status === 'done' || task.status === 'canceled';
          const completedAt = completed ? task.completed_at ?? null : null;
          const writable = owner?.availability === 'available' && !owner.project?.archived_at && item.availability === 'available';
          return <li key={`${task.project_id}:${task.id}`} className={`${rows.row} ${styles.taskRow} ${styles.dashboardRow} ${completed ? styles.taskDone : ''}`} onClick={event => { if (!disabled && !(event.target as HTMLElement).closest('button,input,a,select,textarea')) onOpen(item); }}>
            <span className={`${styles.taskUserMarker} ${rows.badges}`}><TaskBadges task={task} /></span>
            <div className={styles.dashboardTaskBody}><button tabIndex={-1} id={`task-open-${task.id}`} type="button" className={`${rows.title} ${styles.taskTitle} ${styles.cardTaskLink}`} disabled={disabled} title={task.title} onClick={() => onOpen(item)}><span className={styles.taskTitleText}>{task.title}</span></button>
              <div className={`${styles.dashboardMeta} ${rows.meta}`}><span>{owner?.name ?? 'Пространство недоступно'}{owner?.project?.archived_at ? ' · Архив' : ''}</span>
                {completedAt && <time dateTime={completedAt}>Завершена: {new Date(completedAt).toLocaleDateString('ru-RU', { timeZone: timezone, day: '2-digit', month: '2-digit', year: 'numeric' })}</time>}
                {!writable && <span>Только чтение</span>}
              </div>
            </div><span className={`${styles.status} ${rows.status}`}>{taskCategory(task) === 'idea' ? `Идея · ${statusNames[task.status]}` : taskCategory(task) === 'inactive' ? `Неактивная · ${statusNames[task.status]}` : statusNames[task.status]}</span>
            {(nearest || task.due) && <span className={rows.dateStack}>
              {nearest && <span className={rows.dateLine} title={days.map(formatDate).join(', ')}><span>{nearest < today ? 'Было запланировано на' : 'План:'}</span>{' '}<span>{formatDate(nearest)}</span>{days.length > 1 && <span className={rows.extraDates}>+{days.length - 1}</span>}</span>}
              {task.due && <span className={`${rows.deadline} ${rows.dateLine}`}><span>Срок:</span>{' '}{task.due.kind === 'date' ? formatDate(task.due.date) : new Intl.DateTimeFormat('ru-RU', { day: '2-digit', month: '2-digit', year: 'numeric', hour: '2-digit', minute: '2-digit', timeZone: timezone }).format(new Date(task.due.at))}</span>}
            </span>}
          </li>;
        })}
      </ul>
    </section>)}
    {query.hasNextPage && <button tabIndex={-1} type="button" className={styles.secondary} disabled={query.isFetchingNextPage} onClick={() => void query.fetchNextPage()}>{query.isFetchingNextPage ? 'Загружаем…' : 'Загрузить следующие задачи'}</button>}
    {diagnostics.length > 0 && <details className={styles.warning}><summary tabIndex={-1}>Проблемы файлов ({diagnostics.length})</summary><ul className={styles.diagnostics}>{diagnostics.map(item => <li key={`${item.path}:${item.code}:${item.message}`}><code>{item.path}</code><p>{item.message}</p></li>)}</ul></details>}
  </div>;
}
