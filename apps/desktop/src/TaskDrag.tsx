import { createContext, useContext, useEffect, useRef, useState } from 'react';
import type { DragEvent, ReactNode, RefObject } from 'react';
import type { TaskView } from './bridge';
import { recurrenceOccurrence } from './recurrence';
import { taskCategory } from './taskActivity';
import type { Placement } from './TaskList';

export type TaskCategory = ReturnType<typeof taskCategory>;
type Source = { view: TaskView; orderEtag: string; projectOnly: boolean };
type DragContext = {
  source: Source | null;
  suppressOpenUntil: RefObject<number>;
  start: (view: TaskView, orderEtag: string, event: DragEvent, projectOnly: boolean) => void;
  clear: () => void;
  drop: (category: TaskCategory, target?: TaskView, placement?: Placement) => void;
  dropOnProject: (id: string) => void;
};
const Context = createContext<DragContext | null>(null);
export function TaskDragProvider({ children, disabled, onDrop, onProjectDrop }: {
  children: ReactNode; disabled: boolean;
  onDrop: (source: Source, category: TaskCategory, target?: TaskView, placement?: Placement) => void;
  onProjectDrop?: (view: TaskView, projectId: string) => void;
}) {
  const [source, setSource] = useState<Source | null>(null);
  const sourceRef = useRef<Source | null>(null);
  const suppressOpenUntil = useRef(0);
  function clear() {
    if (sourceRef.current) suppressOpenUntil.current = Date.now() + 300;
    sourceRef.current = null; setSource(null);
  }
  useEffect(() => { if (disabled) clear(); }, [disabled]);
  useEffect(() => {
    const cancel = (event: KeyboardEvent) => { if (event.key === 'Escape' && sourceRef.current) { event.preventDefault(); clear(); } };
    window.addEventListener('keydown', cancel);
    return () => window.removeEventListener('keydown', cancel);
  }, []);
  return <Context.Provider value={{ source, suppressOpenUntil, clear,
    start(view, orderEtag, event, projectOnly) {
      if (disabled || recurrenceOccurrence(view.task)) { event.preventDefault(); return; }
      sourceRef.current = { view, orderEtag, projectOnly }; setSource(sourceRef.current);
      event.dataTransfer.effectAllowed = 'move';
      event.dataTransfer.setData('application/x-pts-task', view.task.id);
      event.dataTransfer.setData('text/plain', view.task.title);
    },
    drop(category, target, placement) {
      const current = sourceRef.current; clear();
      if (current && !current.projectOnly && !disabled && !(target && recurrenceOccurrence(target.task))) onDrop(current, category, target, placement);
    },
    dropOnProject(id) {
      const current = sourceRef.current; clear();
      if (current && !disabled && current.view.task.project_id !== id) onProjectDrop?.(current.view, id);
    },
  }}>{children}</Context.Provider>;
}
export function useTaskDrag() {
  const context = useContext(Context);
  if (!context) throw new Error('TaskList must be inside TaskDragProvider');
  return context;
}
export function useProjectTaskDrag() { return useContext(Context); }
export function TaskDropZone({ category, disabled, children }: { category: TaskCategory; disabled: boolean; children: ReactNode }) {
  const drag = useTaskDrag();
  const accepts = !disabled && drag.source && !drag.source.projectOnly && taskCategory(drag.source.view.task) !== category;
  return <div data-task-category={category} onDragOver={event => {
    if (!accepts) return;
    event.preventDefault(); event.dataTransfer.dropEffect = 'move';
  }} onDrop={event => {
    if (!accepts) return;
    event.preventDefault(); event.stopPropagation(); drag.drop(category);
  }}>{children}</div>;
}
