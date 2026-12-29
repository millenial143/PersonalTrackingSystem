import { useMemo, useState, useSyncExternalStore, type FormEvent } from 'react';
import styles from './App.module.css';

const storageKey = 'pts.project-terminal-actions';
const changed = new window.EventTarget();

export type ProjectAction = { id: string; name: string; command: string; keepOpen: boolean };
type ActionDraft = Omit<ProjectAction, 'id'>;
const emptyAction: ActionDraft = { name: '', command: '', keepOpen: false };

function readStorage() {
  return window.localStorage?.getItem(storageKey) ?? '[]';
}

function subscribe(listener: () => void) {
  changed.addEventListener('change', listener);
  window.addEventListener('storage', listener);
  return () => {
    changed.removeEventListener('change', listener);
    window.removeEventListener('storage', listener);
  };
}

export function useProjectActions(): ProjectAction[] {
  const raw = useSyncExternalStore(subscribe, readStorage);
  return useMemo(() => {
    try {
      const actions: unknown = JSON.parse(raw);
      if (!Array.isArray(actions)) return [];
      return actions.filter((action): action is ProjectAction => action && typeof action.id === 'string'
        && typeof action.name === 'string' && action.name.trim() !== '' && action.name.length <= 80
        && typeof action.command === 'string' && action.command.trim() !== '' && action.command.length <= 4096
        && typeof action.keepOpen === 'boolean');
    } catch { return []; }
  }, [raw]);
}

function persistActions(actions: ProjectAction[]) {
  window.localStorage.setItem(storageKey, JSON.stringify(actions));
  changed.dispatchEvent(new window.Event('change'));
}

export function ProjectActionSettings({ disabled }: { disabled: boolean }) {
  const actions = useProjectActions();
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState(emptyAction);
  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = draft.name.trim();
    if (!name || !draft.command.trim()) return;
    const next = { ...draft, name, id: editing ?? crypto.randomUUID() };
    persistActions(editing ? actions.map(action => action.id === editing ? next : action) : [...actions, next]);
    reset();
  }
  function reset() { setEditing(null); setDraft(emptyAction); }
  return <section className={styles.settingsSection} aria-label="Действия пространств">
    <h3>Действия пространств</h3>
    <p className={styles.agentHint}>Команда выполняется через sh в папке пространства по выбору в его контекстном меню. Действия сохраняются на этом устройстве.</p>
    {actions.map(action => <div key={action.id} className={styles.databaseActions}>
      <span>{action.name}</span>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled} onClick={() => { setEditing(action.id); setDraft(action); }} aria-label={`Изменить ${action.name}`}>Изменить</button>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled} onClick={() => {
        persistActions(actions.filter(item => item.id !== action.id));
        if (editing === action.id) reset();
      }} aria-label={`Удалить ${action.name}`}>Удалить</button>
    </div>)}
    <form onSubmit={save}>
      <label>Название действия<input value={draft.name} disabled={disabled} maxLength={80} required placeholder="Открыть Codex CLI" onChange={event => setDraft({ ...draft, name: event.target.value })} /></label>
      <label>Команда<textarea rows={2} value={draft.command} disabled={disabled} maxLength={4096} required placeholder="codex_proxy" onChange={event => setDraft({ ...draft, command: event.target.value })} /></label>
      <p className={styles.agentHint}>Например, <code>touch заметка.txt &amp;&amp; setsid -f kate заметка.txt &lt;/dev/null &gt;/dev/null 2&gt;&amp;1</code> оставит Kate открытым после закрытия терминала.</p>
      <label><input type="checkbox" checked={draft.keepOpen} disabled={disabled} onChange={event => setDraft({ ...draft, keepOpen: event.target.checked })} /> Оставлять терминал открытым после выполнения</label>
      <div className={styles.databaseActions}>
        <button tabIndex={-1} type="submit" className={styles.primary} disabled={disabled || !draft.name.trim() || !draft.command.trim()}>{editing ? 'Сохранить действие' : 'Добавить действие'}</button>
        {editing && <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled} onClick={reset}>Отмена</button>}
      </div>
    </form>
  </section>;
}
