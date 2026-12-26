import { useContext, useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import * as Dialog from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import type { DatabaseInfo } from '../../../packages/contracts';
import { adoptDatabaseContext, changeDatabase, chooseDatabaseFile, getDatabase, isDesktop, normalizeError } from './bridge';
import { DiscardDialog, InstructionsEditor } from './ProjectInstructions';
import styles from './App.module.css';
import { TaskDisplaySettings } from './TaskDisplaySettings';
import { SyncSettings } from './SyncSettings';
import { SettingsLeaveContext } from './settingsLeave';
import { TooltipSettings } from './TooltipSettings';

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
  async function choose(mode: 'create' | 'open' | 'export') {
    setChoosing(true); setPickerError(null); setNotice(''); mutation.reset();
    try {
      const path = await chooseDatabaseFile(mode);
      if (path) { const action = () => mutation.mutate({ mode, path }); if (mode === 'export') action(); else beforeSwitch(action); }
    } catch (cause) { setPickerError(cause); }
    finally { setChoosing(false); }
  }
  const error = mutation.error ?? pickerError;
  return <section className={styles.settingsSection} aria-label="Управление базой задач">
    {!recovery && <h3>База задач</h3>}
    {database && <><p className={styles.agentHint}>Открытая база</p><code className={styles.databasePath}>{database.path}</code><p className={styles.agentHint}>ID: {database.database_id}</p></>}
    <p className={styles.agentHint}>Задачи, проекты и шаблоны находятся в отдельном файле SQLite. «Сохранить копию» создаёт готовый к передаче файл. Права MCP остаются на этом устройстве.</p>
    <div className={styles.databaseActions}><button type="button" className={styles.secondary} disabled={busy || disabled} onClick={() => void choose('create')}>Создать базу…</button><button type="button" className={styles.secondary} disabled={busy || disabled} onClick={() => void choose('open')}>Открыть базу…</button><button type="button" className={styles.secondary} disabled={busy || disabled || !database?.available} onClick={() => void choose('export')}>Сохранить копию…</button></div>
    {busy && <p className={styles.notice}>Выполняем операцию с базой…</p>}
    {Boolean(error) && <div role="alert" className={styles.error}><p>{normalizeError(error).message}</p><p>Операция не подтверждена. Проверьте текущую базу или повторите запрос.</p>{mutation.variables && normalizeError(error).retryable && <button type="button" className={styles.textButton} disabled={busy} onClick={() => mutation.variables && mutation.mutate(mutation.variables)}>Повторить операцию</button>}</div>}
    {notice && <p className={styles.notice} role="status">{notice}</p>}
  </section>;
}

export function ApplicationSettingsDialog({ open, onOpenChange, database, onChanged, beforeSwitch, instructionsDisabled = false }: {
  open: boolean; onOpenChange: (open: boolean) => void; database: DatabaseInfo; onChanged: (info: DatabaseInfo) => Promise<void>; beforeSwitch: (action: () => void) => void;
  instructionsDisabled?: boolean;
}) {
  const [dirty, setDirty] = useState(false);
  const [syncDirty, setSyncDirty] = useState(false);
  const [syncBusy, setSyncBusy] = useState(false);
  const [editorBusy, setEditorBusy] = useState(false);
  const [databaseBusy, setDatabaseBusy] = useState(false);
  const [pending, setPending] = useState<{ action: () => void } | null>(null);
  const busy = editorBusy || databaseBusy || syncBusy;
  function leave(action: () => void) { if (busy) return; if (dirty || syncDirty) setPending({ action }); else action(); }
  const registerLeave = useContext(SettingsLeaveContext);
  useEffect(() => {
    if (!open || !registerLeave) return;
    registerLeave(action => { if (busy) return; if (dirty || syncDirty) setPending({ action }); else action(); });
    return () => registerLeave(null);
  }, [open, registerLeave, busy, dirty, syncDirty]);
  return <>
    <Dialog.Root open={open} onOpenChange={next => { if (next) onOpenChange(true); else leave(() => onOpenChange(false)); }}><Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={`${styles.dialog} ${styles.settingsDialog}`}>
      <Dialog.Title className={styles.dialogTitle}>Настройки приложения</Dialog.Title>
      <Dialog.Description className={styles.dialogDescription}>Выберите отдельную базу задач и настройте общий текст для AGENTS.md.</Dialog.Description>
      <button type="button" className={styles.closeButton} aria-label="Закрыть настройки приложения" disabled={busy} onClick={() => leave(() => onOpenChange(false))}><X size={18} /></button>
      <DatabaseSettings database={database} onChanged={onChanged} beforeSwitch={action => { if (dirty || syncDirty) setPending({ action: () => beforeSwitch(action) }); else beforeSwitch(action); }} onBusyChange={setDatabaseBusy} disabled={editorBusy || syncBusy} />
      <SyncSettings disabled={databaseBusy || editorBusy} onBusyChange={setSyncBusy} onDirtyChange={setSyncDirty} onDatabaseChanged={onChanged} beforeRestore={action => { if (dirty) setPending({ action: () => beforeSwitch(action) }); else beforeSwitch(action); }} />
      <TaskDisplaySettings disabled={busy} />
      <TooltipSettings disabled={busy} />
      <InstructionsEditor disabled={databaseBusy || syncBusy || instructionsDisabled} onDirtyChange={setDirty} onBusyChange={setEditorBusy} />
    </Dialog.Content></Dialog.Portal></Dialog.Root>
    <DiscardDialog open={Boolean(pending)} onStay={() => setPending(null)} onDiscard={() => { const action = pending?.action; setPending(null); setDirty(false); setSyncDirty(false); action?.(); }} />
  </>;
}
