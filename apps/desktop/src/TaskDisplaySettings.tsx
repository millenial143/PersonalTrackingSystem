import { useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import styles from './App.module.css';
import workspace from './SettingsWorkspace.module.css';

export const TASK_PAGE_SIZE_KEY = 'pts.task-page-size';
export const TASK_PAGE_SIZES_KEY = 'pts.task-page-sizes';
export const DEFAULT_TASK_PAGE_SIZE = 20;
export const taskPageCategories = ['active', 'inactive', 'idea', 'completed', 'dashboard'] as const;
export type TaskPageCategory = typeof taskPageCategories[number];
export type TaskPageSizes = Record<TaskPageCategory, number>;
const labels: Record<TaskPageCategory, string> = { active: 'Открытые задачи', inactive: 'Неактивные задачи', idea: 'Идеи', completed: 'Завершённые задачи', dashboard: 'Задачи в обзоре' };
const changed = 'pts:task-page-size';
const valid = (value: unknown): value is number => typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 500;

export function readTaskPageSize(category: TaskPageCategory = 'active'): number {
  try {
    const legacy = Number(window.localStorage.getItem(TASK_PAGE_SIZE_KEY) ?? window.localStorage.getItem('ltt.task-page-size'));
    const fallback = valid(legacy) ? legacy : DEFAULT_TASK_PAGE_SIZE;
    try {
      const saved = JSON.parse(window.localStorage.getItem(TASK_PAGE_SIZES_KEY) ?? window.localStorage.getItem('ltt.task-page-sizes') ?? 'null');
      return saved && typeof saved === 'object' && valid(saved[category]) ? saved[category] : fallback;
    } catch { return fallback; }
  } catch { return DEFAULT_TASK_PAGE_SIZE; }
}
function subscribe(listener: () => void) {
  window.addEventListener(changed, listener);
  window.addEventListener('storage', listener);
  return () => { window.removeEventListener(changed, listener); window.removeEventListener('storage', listener); };
}
export function useTaskPageSize(category: TaskPageCategory = 'active') {
  return useSyncExternalStore(subscribe, () => readTaskPageSize(category), () => DEFAULT_TASK_PAGE_SIZE);
}
export function saveTaskPageSizes(values: TaskPageSizes) {
  if (taskPageCategories.some(category => !valid(values[category]))) throw new Error('Укажите целое число от 1 до 500 для каждой категории.');
  // One storage write: a failure cannot leave only some categories updated.
  window.localStorage.setItem(TASK_PAGE_SIZES_KEY, JSON.stringify(values));
  window.dispatchEvent(new Event(changed));
}
export function saveTaskPageSize(value: number, category?: TaskPageCategory) {
  const values = Object.fromEntries(taskPageCategories.map(key => [key, category && category !== key ? readTaskPageSize(key) : value])) as TaskPageSizes;
  saveTaskPageSizes(values);
}

function draftValues(values: TaskPageSizes): Record<TaskPageCategory, string> {
  return { active: String(values.active), inactive: String(values.inactive), idea: String(values.idea),
    completed: String(values.completed), dashboard: String(values.dashboard) };
}

export function TaskDisplaySettings({ disabled = false, onDirtyChange }: { disabled?: boolean; onDirtyChange?: (dirty: boolean) => void }) {
  const active = useTaskPageSize('active'), inactive = useTaskPageSize('inactive'), idea = useTaskPageSize('idea'), completed = useTaskPageSize('completed'), dashboard = useTaskPageSize('dashboard');
  const saved = useMemo(() => ({ active, inactive, idea, completed, dashboard }), [active, inactive, idea, completed, dashboard]);
  const [base, setBase] = useState(saved);
  const [draft, setDraft] = useState(() => draftValues(saved));
  const [notice, setNotice] = useState('');
  const [error, setError] = useState('');
  const dirty = taskPageCategories.some(category => draft[category] !== String(base[category]));
  const changedElsewhere = taskPageCategories.some(category => base[category] !== saved[category]);
  useEffect(() => {
    if (dirty || !changedElsewhere) return;
    setBase(saved);
    setDraft(draftValues(saved));
  }, [dirty, changedElsewhere, saved]);
  useEffect(() => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);
  return <section className={styles.settingsSection} aria-label="Отображение задач">
    <h3>Отображение задач</h3>
    <form onSubmit={event => {
      event.preventDefault();
      if (disabled || !dirty) return;
      try {
        const values = Object.fromEntries(taskPageCategories.map(category => [category, Number(draft[category])])) as TaskPageSizes;
        saveTaskPageSizes(values);
        setBase(values);
        setDraft(draftValues(values));
        setError('');
        setNotice('Количество задач сохранено.');
      }
      catch (reason) { setError(reason instanceof Error && reason.message.startsWith('Укажите') ? reason.message : 'Не удалось сохранить настройку на устройстве.'); }
    }}>
      <p className={styles.agentHint}>От 1 до 500 задач за раз для каждой категории. Применяется после сохранения на этом устройстве.</p>
      {dirty && changedElsewhere && <p className={styles.warning}>Количество задач изменилось в другом окне. Можно загрузить сохранённые значения или заменить их вашим черновиком.</p>}
      <div className={workspace.numericFields}>{taskPageCategories.map(category => <div key={category}>
        <label htmlFor={`task-page-size-${category}`}>{labels[category]}</label>
        <input id={`task-page-size-${category}`} className={styles.agentInput} type="number" min={1} max={500} step={1} required value={draft[category]} disabled={disabled} onChange={event => { setDraft(previous => ({ ...previous, [category]: event.target.value })); setNotice(''); setError(''); }} />
      </div>)}</div>
      <div className={styles.databaseActions}>
        <button tabIndex={-1} className={styles.secondary} type="submit" disabled={disabled || !dirty}>{dirty && changedElsewhere ? 'Сохранить мои значения' : 'Сохранить количество'}</button>
        {dirty && changedElsewhere && <button tabIndex={-1} className={styles.textButton} type="button" disabled={disabled} onClick={() => {
          setBase(saved); setDraft(draftValues(saved)); setNotice(''); setError('');
        }}>Загрузить сохранённые значения</button>}
      </div>
      {error && <p role="alert" className={styles.error}>{error}</p>}
      {notice && <p role="status" className={styles.notice}>{notice}</p>}
    </form>
  </section>;
}
