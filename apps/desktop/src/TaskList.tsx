import { useEffect, useRef, useState } from 'react';
import type { DragEvent } from 'react';
import { GripVertical, Trash2 } from 'lucide-react';
import type { TaskView } from './bridge';
import styles from './App.module.css';
import { UserTaskBadge } from './userTask';
import { taskCategory } from './taskActivity';
import { DeleteTaskDialog } from './DeleteTaskDialog';
import controls from './TaskControls.module.css';

export type Placement = 'before' | 'after';
export const isCompleted = (view: TaskView) => ['done', 'canceled'].includes(view.task.status);
export function projectRootTasks(views: TaskView[], complete: boolean) {
  const available = views.filter(view => !view.task.deleted_at);
  const ids = new Set(available.map(view => view.task.id));
  // An unloaded parent is not an orphan. Recover missing/deleted parents only
  // once the complete project snapshot has been read successfully.
  return available.filter(view => !view.task.parent_task_id || (complete && !ids.has(view.task.parent_task_id)));
}
export function completedNewestFirst(views: TaskView[]) {
  const time = (view: TaskView) => {
    const value = Date.parse(view.task.completed_at ?? view.task.updated_at);
    return Number.isFinite(value) ? value : 0;
  };
  return [...views].sort((a, b) => time(b) - time(a) || a.task.id.localeCompare(b.task.id));
}
export function projectTaskPositions(views: TaskView[], complete = true) {
  const roots = projectRootTasks(views, complete);
  return new Map([...roots.filter(view => taskCategory(view.task) === 'active'), ...(complete ? [...roots.filter(view => taskCategory(view.task) === 'inactive'), ...roots.filter(view => taskCategory(view.task) === 'idea'), ...completedNewestFirst(roots.filter(isCompleted))] : [])].map((view, index) => [view.task.id, index + 1]));
}

export function TaskList({ views, startNumber, label, disabled, openingDisabled, orderEtag, onToggle, onOpen, onMove, onBusyChange }: {
  views: TaskView[]; startNumber: number; label: string; disabled: boolean; openingDisabled: boolean; orderEtag: string | null;
  onToggle: (view: TaskView) => void; onOpen: (view: TaskView) => void;
  onMove: (view: TaskView, target: TaskView, placement: Placement, orderEtag: string) => void;
  onBusyChange?: (busy: boolean) => void;
}) {
  const drag = useRef<{ view: TaskView; orderEtag: string } | null>(null);
  const [dragId, setDragId] = useState<string | null>(null);
  const [hint, setHint] = useState<{ id: string; placement: Placement } | null>(null);
  const suppressOpenUntil = useRef(0);
  const [deleting, setDeleting] = useState<TaskView | null>(null);
  const movable = !disabled && Boolean(orderEtag);
  function clearDrag() {
    if (drag.current) suppressOpenUntil.current = Date.now() + 300;
    drag.current = null; setDragId(null); setHint(null);
  }
  useEffect(() => {
    if (!movable || (drag.current && !views.some(view => view.task.id === drag.current?.view.task.id))) clearDrag();
  }, [movable, views]);
  useEffect(() => {
    const cancel = (event: KeyboardEvent) => { if (event.key === 'Escape' && drag.current) { event.preventDefault(); clearDrag(); } };
    window.addEventListener('keydown', cancel);
    return () => window.removeEventListener('keydown', cancel);
  }, []);
  function open(view: TaskView) {
    if (!openingDisabled && !drag.current && Date.now() >= suppressOpenUntil.current) onOpen(view);
  }
  function dropPlacement(event: DragEvent<HTMLLIElement>): Placement {
    const bounds = event.currentTarget.getBoundingClientRect();
    return event.clientY < bounds.top + bounds.height / 2 ? 'before' : 'after';
  }
  function canDrop(target: TaskView) {
    const source = drag.current?.view;
    return movable && target.availability === 'available' && !target.task.deleted_at && source && source.task.id !== target.task.id && source.task.project_id === target.task.project_id && taskCategory(source.task) === taskCategory(target.task);
  }
  return <><ul className={styles.tasks} aria-label={label}>{views.map((view, index) => {
    const done = isCompleted(view);
    const writable = movable && view.availability === 'available' && !view.task.deleted_at;
    return <li key={view.task.id} data-task-id={view.task.id} className={`${styles.taskRow} ${styles.clickableTaskRow} ${done ? styles.taskDone : ''} ${dragId === view.task.id ? styles.taskDragging : ''} ${hint?.id === view.task.id ? (hint.placement === 'before' ? styles.dropBefore : styles.dropAfter) : ''}`}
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
        const source = drag.current!;
        const placement = dropPlacement(event);
        clearDrag(); onMove(source.view, view, placement, source.orderEtag);
      }}>
      <button id={`task-drag-${view.task.id}`} type="button" className={styles.dragHandle} draggable={writable} disabled={!writable}
        aria-label={`Переместить задачу: ${view.task.title}`} title="Перетащите для изменения порядка. С клавиатуры: Alt + ↑ / ↓" aria-describedby="task-order-help"
        onClick={event => event.stopPropagation()}
        onKeyDown={event => {
          if (!event.altKey || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
          event.preventDefault(); event.stopPropagation();
          if (!writable || !orderEtag) return;
          const target = views[index + (event.key === 'ArrowUp' ? -1 : 1)];
          if (target) onMove(view, target, event.key === 'ArrowUp' ? 'before' : 'after', orderEtag);
        }}
        onDragStart={event => {
          if (!writable || !orderEtag) { event.preventDefault(); return; }
          drag.current = { view, orderEtag }; setDragId(view.task.id); setHint(null);
          event.dataTransfer.effectAllowed = 'move';
          event.dataTransfer.setData('application/x-pts-task', view.task.id);
          event.dataTransfer.setData('text/plain', view.task.title);
        }} onDragEnd={clearDrag}><GripVertical size={17} aria-hidden="true" /></button>
      <span className={styles.taskNumber} aria-label={`Номер задачи: ${startNumber + index}`}>{startNumber + index}</span>
      <input type="checkbox" checked={done} disabled={disabled || view.availability !== 'available'} onClick={event => event.stopPropagation()} onChange={() => onToggle(view)} aria-label={`${done ? 'Вернуть в работу' : 'Завершить'}: ${view.task.title}`} />
      <button type="button" id={`task-open-${view.task.id}`} className={`${styles.taskTitle} ${styles.cardTaskLink}`} disabled={openingDisabled} onClick={event => { event.stopPropagation(); open(view); }}>{view.task.title}{' '}<UserTaskBadge task={view.task} /></button>
      {view.task.due && <span className={styles.taskDue}>{view.task.due.kind === 'date' ? view.task.due.date : new Date(view.task.due.at).toLocaleDateString('ru-RU', { timeZone: view.task.due.timezone })}</span>}
      {view.task.status === 'doing' && <span className={styles.status}>В работе</span>}
      {view.task.status === 'waiting' && <span className={styles.status}>Ожидание</span>}
      {view.task.status === 'canceled' && <span className={styles.status}>Отменено</span>}
      <button type="button" className={`${controls.deleteButton} ${controls.rowDelete}`} aria-label={`Удалить задачу: ${view.task.title}`} title="Удалить задачу" disabled={disabled || view.availability !== 'available' || Boolean(view.task.deleted_at)} onClick={event => { event.stopPropagation(); clearDrag(); setDeleting(view); }}><Trash2 size={17} aria-hidden="true" /></button>
    </li>;
  })}</ul>{deleting && <DeleteTaskDialog view={deleting} onBusyChange={onBusyChange} onCancel={() => setDeleting(null)} onDeleted={() => setDeleting(null)} />}</>;
}
