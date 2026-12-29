import { useCallback, useContext, useEffect, useId, useRef, useState } from 'react';
import type { KeyboardEvent, ReactNode, RefObject } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import * as Dialog from '@radix-ui/react-dialog';
import { Database, FileText, PencilLine, RefreshCw, SlidersHorizontal, X } from 'lucide-react';
import type { DatabaseInfo } from '../../../packages/contracts';
import { adoptDatabaseContext, changeDatabase, chooseDatabaseFile, getDatabase, isDesktop, normalizeError } from './bridge';
import { DiscardDialog, InstructionsEditor } from './ProjectInstructions';
import styles from './App.module.css';
import { DesignThemeSettings } from './DesignThemeSettings';
import { AfishaBanner } from './AfishaBanner';
import { TaskDisplaySettings } from './TaskDisplaySettings';
import { SyncSettings } from './SyncSettings';
import { SettingsLeaveContext } from './settingsLeave';
import { TooltipSettings } from './TooltipSettings';
import { ProjectActionSettings } from './ProjectActionSettings';
import { saveWindowClosePreference, useWindowClosePreference, type WindowClosePreference } from './windowClosePreference';
import workspace from './SettingsWorkspace.module.css';

export type DatabaseSession = { database: DatabaseInfo; observed: DatabaseInfo | null; error: unknown; adopt: (database: DatabaseInfo) => Promise<void> };

/** Polling detects external changes; it never silently adopts another database. */
export function DatabaseWorkspace({ children }: { children: (session: DatabaseSession) => ReactNode }) {
  const client = useQueryClient();
  const [database, setDatabase] = useState<DatabaseInfo | null>(null);
  const [observed, setObserved] = useState<DatabaseInfo | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState(true);
  const [recoveryDatabase, setRecoveryDatabase] = useState<DatabaseInfo | null>(null);
  const generation = useRef(0);
  const current = useRef<DatabaseInfo | null>(null);
  async function adopt(next: DatabaseInfo) {
    generation.current += 1;
    await client.cancelQueries();
    client.clear();
    adoptDatabaseContext(next.context);
    current.current = next; setDatabase(next); setObserved(null); setError(null); setRecoveryDatabase(null); setLoading(false);
  }
  useEffect(() => {
    if (!isDesktop) return;
    let active = true; let pending = false;
    async function poll() {
      if (pending || document.visibilityState === 'hidden') return;
      pending = true; const version = generation.current;
      try {
        const info = await getDatabase();
        if (!active || version !== generation.current) return;
        if (!info.available) {
          setError(new Error(info.message ?? 'Файл выбранной базы недоступен.'));
          if (!current.current) { setRecoveryDatabase(info); adoptDatabaseContext(info.context); }
          return;
        }
        setError(null);
        if (!current.current) { adoptDatabaseContext(info.context); current.current = info; setDatabase(info); }
        else setObserved(info.context === current.current.context ? null : info);
      } catch (cause) { if (active && version === generation.current) setError(cause); }
      finally { pending = false; if (active) setLoading(false); }
    }
    void poll();
    const timer = window.setInterval(() => void poll(), 2000);
    window.addEventListener('focus', poll);
    return () => { active = false; window.clearInterval(timer); window.removeEventListener('focus', poll); };
  }, []);
  if (!isDesktop) return <main className={styles.browserWarning}><h1>Откройте настольное приложение</h1><p>Базы и задачи доступны в окне приложения.</p></main>;
  if (!database) return <main className={styles.databaseRecovery}>
    <h1>База задач</h1>
    {loading ? <p>Открываем базу…</p> : <><p>Не удалось открыть выбранную базу. Исходный файл не заменяется пустой базой.</p><div role="alert" className={styles.error}>{normalizeError(error).message}</div><DatabaseSettings database={recoveryDatabase} onChanged={adopt} beforeSwitch={action => action()} recovery /></>}
  </main>;
  return <>{children({ database, observed, error, adopt })}</>;
}

export function DatabaseSettings({ database, onChanged, beforeSwitch, recovery = false, onBusyChange, disabled = false }: {
  database: DatabaseInfo | null; onChanged: (info: DatabaseInfo) => Promise<void>; beforeSwitch: (action: () => void) => void; recovery?: boolean; onBusyChange?: (busy: boolean) => void; disabled?: boolean;
}) {
  const [pickerError, setPickerError] = useState<unknown>(null);
  const [choosing, setChoosing] = useState(false);
  const [notice, setNotice] = useState('');
  const attempts = useRef(new Map<string, string>());
  const mutation = useMutation({
    mutationFn: async ({ mode, path }: { mode: 'create' | 'open' | 'export'; path: string }) => {
      const key = JSON.stringify([database?.context, mode, path]);
      const requestId = attempts.current.get(key) ?? crypto.randomUUID(); attempts.current.set(key, requestId);
      return changeDatabase(mode, path, requestId);
    },
    onSuccess: async (result, attempt) => {
      if (attempt.mode === 'export') setNotice(`Копия сохранена: ${result.path}. Открытая база не изменилась.`);
      else {
        const selected = await getDatabase();
        if (!selected.available) throw new Error(selected.message ?? 'Выбранная база недоступна.');
        if (selected.context !== result.context) {
          attempts.current.delete(JSON.stringify([database?.context, attempt.mode, attempt.path]));
          throw { code: 'CONFLICT', message: 'Операция завершена, но в другом окне уже выбрана другая база. Обновите выбранную базу в окне приложения.', retryable: false, field_errors: {}, request_id: null, current: selected };
        }
        await onChanged(selected);
      }
      attempts.current.delete(JSON.stringify([database?.context, attempt.mode, attempt.path]));
    },
  });
  const busy = choosing || mutation.isPending;
  useEffect(() => { onBusyChange?.(busy); }, [busy, onBusyChange]);
  function run(attempt: { mode: 'create' | 'open' | 'export'; path: string }) {
    const action = () => mutation.mutate(attempt);
    if (attempt.mode === 'export') action(); else beforeSwitch(action);
  }
  async function choose(mode: 'create' | 'open' | 'export') {
    setChoosing(true); setPickerError(null); setNotice(''); mutation.reset();
    try {
      const path = await chooseDatabaseFile(mode);
      if (path) run({ mode, path });
    } catch (cause) { setPickerError(cause); }
    finally { setChoosing(false); }
  }
  const error = mutation.error ?? pickerError;
  return <section className={styles.settingsSection} aria-label="Управление базой задач">
    {!recovery && <h3>База задач</h3>}
    {database && <><p className={styles.agentHint}>Открытая база</p><code className={styles.databasePath}>{database.path}</code><p className={styles.agentHint}>ID: {database.database_id}</p></>}
    <p className={styles.agentHint}>Задачи, пространства и шаблоны находятся в отдельном файле SQLite. «Сохранить копию» создаёт готовый к передаче файл. Права MCP остаются на этом устройстве.</p>
    <div className={styles.databaseActions}><button tabIndex={-1} type="button" className={styles.secondary} disabled={busy || disabled} onClick={() => void choose('create')}>Создать базу…</button><button tabIndex={-1} type="button" className={styles.secondary} disabled={busy || disabled} onClick={() => void choose('open')}>Открыть базу…</button><button tabIndex={-1} type="button" className={styles.secondary} disabled={busy || disabled || !database?.available} onClick={() => void choose('export')}>Сохранить копию…</button></div>
    {busy && <p className={styles.notice}>Выполняем операцию с базой…</p>}
    {Boolean(error) && <div role="alert" className={styles.error}><p>{normalizeError(error).message}</p><p>Операция не подтверждена. Проверьте текущую базу или повторите запрос.</p>{mutation.variables && normalizeError(error).retryable && <button tabIndex={-1} type="button" className={styles.textButton} disabled={busy || disabled} onClick={() => mutation.variables && run(mutation.variables)}>Повторить операцию</button>}</div>}
    {notice && <p className={styles.notice} role="status">{notice}</p>}
  </section>;
}

const sections = [
  { id: 'database', title: 'Данные', icon: Database },
  { id: 'sync', title: 'Синхронизация', icon: RefreshCw },
  { id: 'interface', title: 'Интерфейс', icon: SlidersHorizontal },
  { id: 'instructions', title: 'Инструкции', icon: FileText },
] as const;
type SectionId = typeof sections[number]['id'];

export function ApplicationSettingsDialog({ open, onOpenChange, database, onChanged, beforeSwitch, instructionsDisabled = false, triggerRef, openConflicts = false }: {
  open: boolean; onOpenChange: (open: boolean) => void; database: DatabaseInfo; onChanged: (info: DatabaseInfo) => Promise<void>; beforeSwitch: (action: () => void) => void;
  openConflicts?: boolean; instructionsDisabled?: boolean; triggerRef?: RefObject<HTMLButtonElement | null>;
}) {
  const instance = useId();
  const windowClosePreference = useWindowClosePreference();
  const [section, setSection] = useState<SectionId>('database');
  useEffect(() => {
    if (open && openConflicts) setSection('sync');
  }, [open, openConflicts]);
  const [instructionsDirty, setInstructionsDirty] = useState(false);
  const [displayDirty, setDisplayDirty] = useState(false);
  const [syncDirty, setSyncDirty] = useState(false);
  const [syncBusy, setSyncBusy] = useState(false);
  const [editorBusy, setEditorBusy] = useState(false);
  const [databaseBusy, setDatabaseBusy] = useState(false);
  const [pending, setPending] = useState<{ action: () => void } | null>(null);
  const busy = editorBusy || databaseBusy || syncBusy;
  const dirtyBySection = { database: false, sync: syncDirty, interface: displayDirty, instructions: instructionsDirty };
  const hasDraft = instructionsDirty || syncDirty || displayDirty;
  const confirmOrRun = useCallback((action: () => void) => {
    if (hasDraft) setPending({ action }); else action();
  }, [hasDraft]);
  const leave = useCallback((action: () => void) => { if (!busy) confirmOrRun(action); }, [busy, confirmOrRun]);
  function switchDatabase(action: () => void) { confirmOrRun(() => beforeSwitch(action)); }
  function close() { leave(() => onOpenChange(false)); }
  const registerLeave = useContext(SettingsLeaveContext);
  useEffect(() => {
    if (!open || !registerLeave) return;
    registerLeave(leave);
    return () => registerLeave(null);
  }, [open, registerLeave, leave]);
  useEffect(() => {
    if (open) return;
    setInstructionsDirty(false); setSyncDirty(false); setDisplayDirty(false); setPending(null);
  }, [open]);
  function tabId(id: SectionId) { return `${instance}-settings-tab-${id}`; }
  function panelId(id: SectionId) { return `${instance}-settings-panel-${id}`; }
  function navigate(event: KeyboardEvent<HTMLButtonElement>, id: SectionId) {
    const index = sections.findIndex(item => item.id === id);
    const relative = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
    if (!relative && event.key !== 'Home' && event.key !== 'End') return;
    event.preventDefault();
    if (busy) return;
    const next = relative ? (index + relative + sections.length) % sections.length : event.key === 'Home' ? 0 : sections.length - 1;
    const nextId = sections[next].id;
    setSection(nextId);
    document.getElementById(tabId(nextId))?.focus();
  }
  const panels: Record<SectionId, ReactNode> = {
    database: <DatabaseSettings database={database} onChanged={onChanged} beforeSwitch={switchDatabase} onBusyChange={setDatabaseBusy} disabled={editorBusy || syncBusy} />,
    sync: <SyncSettings focusConflicts={open && openConflicts ? 1 : undefined} disabled={databaseBusy || editorBusy} onBusyChange={setSyncBusy} onDirtyChange={setSyncDirty} onDatabaseChanged={onChanged} beforeRestore={switchDatabase} />,
    interface: <><DesignThemeSettings disabled={busy} /><TaskDisplaySettings disabled={busy} onDirtyChange={setDisplayDirty} /><TooltipSettings disabled={busy} />
      {isDesktop && <label>При закрытии окна
        <select value={windowClosePreference} disabled={busy} onChange={event => saveWindowClosePreference(event.target.value as WindowClosePreference)}>
          <option value="ask">Спрашивать</option>
          <option value="tray">Сворачивать в трей</option>
          <option value="quit">Выходить из приложения</option>
        </select>
      </label>}
      {isDesktop && <ProjectActionSettings disabled={busy} />}
    </>,
    instructions: <InstructionsEditor disabled={databaseBusy || syncBusy || instructionsDisabled} onDirtyChange={setInstructionsDirty} onBusyChange={setEditorBusy} />,
  };
  return <>
    <Dialog.Root open={open} onOpenChange={next => { if (next) onOpenChange(true); else close(); }}><Dialog.Portal><Dialog.Overlay className={styles.overlay} />
      <Dialog.Content className={`${styles.dialog} ${workspace.dialog}`} aria-describedby={undefined}
        onOpenAutoFocus={event => {
          event.preventDefault();
          document.getElementById(tabId(section))?.focus();
        }} onCloseAutoFocus={event => {
          if (!triggerRef?.current) return;
          event.preventDefault();
          triggerRef.current.focus();
        }}>
      <header className={workspace.header}>
        <Dialog.Title className={styles.dialogTitle}>Настройки приложения</Dialog.Title>
        <button tabIndex={-1} type="button" className={styles.closeButton} aria-label="Закрыть настройки приложения" disabled={busy} onClick={close}><X size={18} /></button>
        <AfishaBanner key={section} inSettings />
      </header>
      <div className={workspace.tabs} role="tablist" aria-label="Разделы настроек">
        {sections.map(({ id, title, icon: Icon }) => {
          const dirty = dirtyBySection[id];
          const dirtyId = `${tabId(id)}-dirty`;
          return <button tabIndex={-1} key={id} id={tabId(id)} type="button" className={workspace.tab} role="tab"
            aria-label={title} aria-selected={section === id} aria-controls={panelId(id)} aria-describedby={dirty ? dirtyId : undefined}
            disabled={busy && section !== id}
            onClick={() => { if (!busy) setSection(id); }} onKeyDown={event => navigate(event, id)}>
            <Icon className={workspace.tabIcon} size={16} aria-hidden="true" />
            {title}
            {dirty && <><PencilLine className={workspace.dirtyIcon} size={14} aria-hidden="true" />
              <span className={workspace.screenReader} id={dirtyId}>Есть несохранённые изменения</span></>}
          </button>;
        })}
      </div>
      {sections.map(({ id }) => <section key={id} id={panelId(id)} className={workspace.panel} role="tabpanel"
        aria-labelledby={tabId(id)} tabIndex={-1} hidden={section !== id}>{panels[id]}</section>)}
    </Dialog.Content></Dialog.Portal></Dialog.Root>
    <DiscardDialog open={Boolean(pending)} onStay={() => setPending(null)} onDiscard={() => { const action = pending?.action; setPending(null); action?.(); }} />
  </>;
}
