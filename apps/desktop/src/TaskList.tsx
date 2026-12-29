import { plannedDates, nearestPlannedDate, formatDate } from './plannedDates';
import { useState } from 'react';
import type { DragEvent } from 'react';
import { Trash2 } from 'lucide-react';
import type { TaskView } from './bridge';
import rows from './TaskRows.module.css';
import styles from './App.module.css';
import { TaskBadges } from './userTask';
import { taskCategory } from './taskActivity';
import { DeleteTaskDialog } from './DeleteTaskDialog';
import controls from './TaskControls.module.css';
import { futureRecurrence, recurrenceOccurrence } from './recurrence';
import { useTaskDrag } from './TaskDrag';

export type Placement = 'before' | 'after';
export const isCompleted = (view: TaskView) => ['done', 'canceled'].includes(view.task.status);
export function projectRootTasks(views: TaskView[], complete: boolean) {
  const available = views.filter(view => !view.task.deleted_at && !recurrenceOccurrence(view.task));
  const ids = new Set(available.map(view => view.task.id));
  // An unloaded parent is not an orphan. Recover missing/deleted parents only
  // once the complete project snapshot has been read successfully.
  return available.filter(view => !view.task.parent_task_id || (complete && !ids.has(view.task.parent_task_id)));
}
export function completedNewestFirst(views: TaskView[]) {
  const time = (view: TaskView) => {
    const value = Date.parse(view.task.completed_at ?? "");
    return Number.isFinite(value) ? value : 0;
  };
  return [...views].sort((a, b) => time(b) - time(a) || a.task.id.localeCompare(b.task.id));
}
export function projectTaskPositions(views: TaskView[], complete = true, now = new Date()) {
  const roots = projectRootTasks(views, complete);
  return new Map([...roots.filter(view => taskCategory(view.task) === 'active' && !futureRecurrence(view.task, now)), ...(complete ? [...roots.filter(view => taskCategory(view.task) === 'inactive'), ...roots.filter(view => taskCategory(view.task) === 'idea'), ...completedNewestFirst(roots.filter(isCompleted))] : [])].map((view, index) => [view.task.id, index + 1]));
}

export function TaskList({ views, startNumber, label, disabled, openingDisabled, orderEtag, onOpen, onMove, onBusyChange }: {
  views: TaskView[]; startNumber: number; label: string; disabled: boolean; openingDisabled: boolean; orderEtag: string | null;
  onOpen: (view: TaskView) => void;
  onMove: (view: TaskView, target: TaskView, placement: Placement, orderEtag: string) => void;
  onBusyChange?: (busy: boolean) => void;
}) {
  const drag = useTaskDrag();
  const [hint, setHint] = useState<{ id: string; placement: Placement } | null>(null);
  const [deleting, setDeleting] = useState<TaskView | null>(null);
  const movable = !disabled && Boolean(orderEtag);
  function clearDrag() { drag.clear(); setHint(null); }
  function open(view: TaskView) {
    if (!openingDisabled && !drag.source && Date.now() >= drag.suppressOpenUntil.current) onOpen(view);
  }
  function dropPlacement(event: DragEvent<HTMLLIElement>): Placement {
    const bounds = event.currentTarget.getBoundingClientRect();
    return event.clientY < bounds.top + bounds.height / 2 ? 'before' : 'after';
  }
  function canDrop(target: TaskView) {
    const source = drag.source?.view;
    return movable && target.availability === 'available' && !target.task.deleted_at && source && !drag.source?.projectOnly && !recurrenceOccurrence(target.task) && !recurrenceOccurrence(source.task) && source.task.id !== target.task.id && source.task.project_id === target.task.project_id && (taskCategory(source.task) !== 'completed' || taskCategory(target.task) !== 'completed');
  }
  return <><ul className={styles.tasks} aria-label={label}>{views.map((view, index) => {
    const done = isCompleted(view);
    const completedAt = done ? view.task.completed_at ?? null : null;
    const days = plannedDates(view.task), nearest = nearestPlannedDate(days);
    const writable = movable && !recurrenceOccurrence(view.task) && view.availability === 'available' && !view.task.deleted_at;
    return <li key={view.task.id} data-task-id={view.task.id} className={`${rows.row} ${styles.taskRow} ${styles.clickableTaskRow} ${done ? styles.taskDone : ''} ${drag.source?.view.task.id === view.task.id ? styles.taskDragging : ''} ${hint?.id === view.task.id ? (hint.placement === 'before' ? styles.dropBefore : styles.dropAfter) : ''}`}
      draggable={writable}
      onDragStart={event => {
        if (!writable || !orderEtag || (event.target as Element).closest('input, select, textarea')) { event.preventDefault(); return; }
        drag.start(view, orderEtag, event, done); setHint(null);
      }} onDragEnd={clearDrag}
      onClick={event => { if (!(event.target as Element).closest('button, input, select, textarea, a')) open(view); }}
      onDragOver={event => {
        if (!canDrop(view)) return;
        event.preventDefault(); event.dataTransfer.dropEffect = 'move';
        setHint({ id: view.task.id, placement: dropPlacement(event) });
      }}
      onDragLeave={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setHint(null); }}
      onDrop={event => {
        if (!canDrop(view)) { clearDrag(); return; }
        event.preventDefault(); event.stopPropagation();
        const placement = dropPlacement(event);
        setHint(null);
        drag.drop(taskCategory(view.task), view, placement);
      }}>
      <span className={styles.taskNumber} aria-label={`Номер задачи: ${startNumber + index}`}>{startNumber + index}</span>
      <span className={`${styles.taskUserMarker} ${rows.badges}`}><TaskBadges task={view.task} /></span>
      <button tabIndex={-1} type="button" id={`task-open-${view.task.id}`} className={`${rows.title} ${styles.taskTitle} ${styles.cardTaskLink}`} disabled={openingDisabled} title={view.task.title} aria-keyshortcuts={writable && !done ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}
        onKeyDown={event => {
          if (!event.altKey || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
          event.preventDefault(); event.stopPropagation();
          if (!writable || done || !orderEtag) return;
          const target = views[index + (event.key === 'ArrowUp' ? -1 : 1)];
          if (target) onMove(view, target, event.key === 'ArrowUp' ? 'before' : 'after', orderEtag);
        }} onClick={event => { event.stopPropagation(); open(view); }}><span className={styles.taskTitleText}>{view.task.title}</span></button>
      {view.task.status === 'doing' && <span className={`${styles.status} ${rows.status}`}>В работе</span>}
      {view.task.status === 'waiting' && <span className={`${styles.status} ${rows.status}`}>Ожидание</span>}
      {view.task.status === 'canceled' && <span className={`${styles.status} ${rows.status}`}>Отменено</span>}
      <button tabIndex={-1} type="button" className={`${controls.deleteButton} ${controls.rowDelete}`} aria-label={`Удалить задачу: ${view.task.title}`} title="Удалить задачу" disabled={disabled || view.availability !== 'available' || Boolean(view.task.deleted_at)} onClick={event => { event.stopPropagation(); clearDrag(); setDeleting(view); }}><Trash2 size={17} aria-hidden="true" /></button>
      {(nearest || view.task.due || completedAt) && <span className={`${styles.taskDates} ${rows.dates}`}>
        {completedAt && <time dateTime={completedAt} aria-label="Дата завершения">{new Date(completedAt).toLocaleDateString('ru-RU', { day: '2-digit', month: '2-digit', year: 'numeric' })}</time>}
        {nearest && <time className={`${styles.taskPlanned} ${rows.dateLine}`} dateTime={nearest} title={days.map(formatDate).join(', ')} aria-label={`План: ${nearest}`}><span>План:</span>{' '}<span>{formatDate(nearest)}</span>{days.length > 1 && <span className={rows.extraDates}>+{days.length - 1}</span>}</time>}
        {view.task.due && <time className={`${styles.taskDue} ${rows.dateLine}`} dateTime={view.task.due.kind === 'date' ? view.task.due.date : view.task.due.at} aria-label={`Дедлайн: ${view.task.due.kind === 'date' ? view.task.due.date : new Date(view.task.due.at).toLocaleDateString('ru-RU', { timeZone: view.task.due.timezone })}`}><span>Срок:</span>{' '}{view.task.due.kind === 'date' ? formatDate(view.task.due.date) : new Date(view.task.due.at).toLocaleDateString('ru-RU', { timeZone: view.task.due.timezone, day: '2-digit', month: '2-digit', year: 'numeric' })}</time>}
      </span>}
    </li>;
  })}</ul>{deleting && <DeleteTaskDialog view={deleting} onBusyChange={onBusyChange} onCancel={() => setDeleting(null)} onDeleted={() => setDeleting(null)} />}</>;
}
