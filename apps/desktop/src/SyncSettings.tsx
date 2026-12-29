import { useEffect, useRef, useState } from 'react';
import { ProcessingSettings } from './ProcessingSettings';
import { DiaryReprocess } from './DiaryReprocess';
import * as Dialog from '@radix-ui/react-dialog';
import { useQueryClient } from '@tanstack/react-query';
import { changeDatabase, chooseDatabaseFile, chooseProjectFolder, normalizeError, syncRequest } from './bridge';
import type { DatabaseInfo, ProjectsListResult } from '../../../packages/contracts';
import styles from './App.module.css';
import syncStyles from './SyncSettings.module.css';

type Settings = { origin: string; has_token: boolean; ca_pem: string; server_id: string | null; diary_folder: string; allow_loopback_http: boolean };
type RecordConflict = {
  kind: string; id: string; local: unknown; local_hash: string; remote: { value: unknown } | null;
  blocked?: boolean; reason?: string | null;
  message?: string; root?: string | null; from?: string | null; to?: string | null;
  retry_allowed?: boolean; retry_reason?: string | null; queued_moves?: number;
  accept_requires_confirmation?: boolean;
};
type FileConflict = { id: string; name: string; local_text: string | null; current: { text: string | null }; copy_name: string; asset?: boolean; path_conflict?: boolean; conflict_version?: string };
type ArchivedConflict = Pick<RecordConflict, 'kind' | 'id' | 'local' | 'remote'> & { archive_id: string; detected_at?: string };
type ConflictList = { records: RecordConflict[]; files: FileConflict[]; archive?: ArchivedConflict[]; next_archive?: string | null };
type ConflictChoice = 'local' | 'server';
type DiaryResult = { sent: number; received: number; conflicts: number; deletions: { id: string; name: string }[] };

const recordKey = (item: RecordConflict) => `record:${item.kind}:${item.id}`;
const fileKey = (item: FileConflict) => `file:${item.asset ? 'asset' : 'diary'}:${item.id}`;

const conflictLabels: Record<string, string> = { task: 'задача', project: 'пространство', order: 'порядок задач', recurrence: 'повторяющаяся задача', move: 'перенос задачи' };

function seriesTitle({ id, local, remote }: Pick<RecordConflict, 'id' | 'local' | 'remote'>): string {
  for (const value of [local, remote?.value]) {
    const records = value as Record<string, { title?: unknown } | null> | null;
    const title = records?.[`task:${id}`]?.title;
    if (typeof title === 'string' && title) return title;
  }
  return id;
}

function archiveTitle(item: ArchivedConflict): string {
  if (item.kind === 'recurrence') return seriesTitle(item);
  for (const value of [item.local, item.remote?.value]) {
    const record = value as { title?: string; project?: { name?: string } } | null;
    const title = record?.title ?? record?.project?.name;
    if (typeof title === 'string' && title) return title;
  }
  return `${conflictLabels[item.kind] ?? 'шаблон'} · ${item.id}`;
}

function display(value: unknown): string {
  if (value === null) return 'Удалено';
  if (typeof value !== 'object') return String(value);
  const record = value as Record<string, unknown>;
  if (typeof record.title === 'string') return JSON.stringify(value, null, 2);
  if (typeof record.text === 'string') return record.text;
  if (record.project) return JSON.stringify(value, null, 2);
  if (typeof record.name === 'string') return JSON.stringify(value, null, 2);
  return JSON.stringify(value, null, 2);
}

export function SyncSettings({ disabled = false, onBusyChange, onDirtyChange, onDatabaseChanged, beforeRestore, focusConflicts }: {
  focusConflicts?: number; disabled?: boolean; onBusyChange: (busy: boolean) => void; onDirtyChange: (dirty: boolean) => void;
  onDatabaseChanged: (info: DatabaseInfo) => Promise<void>; beforeRestore: (action: () => void) => void;
}) {
  const client = useQueryClient();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [processingDirty, setProcessingDirty] = useState(false);
  const [processingBusy, setProcessingBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const [error, setError] = useState<unknown>(null);
  const [conflicts, setConflicts] = useState<ConflictList>({ records: [], files: [] });
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [visibleCount, setVisibleCount] = useState(10);
  const focusPending = useRef(false);
  const conflictHeading = useRef<HTMLHeadingElement>(null);
  const [deletions, setDeletions] = useState<DiaryResult['deletions']>([]);
  const [importOptions, setImportOptions] = useState<{ serverId: string; types: { id: string; name: string }[]; pending_diary_type?: string } | null>(null);
  const [importType, setImportType] = useState('');
  const [savingBackup, setSavingBackup] = useState(false);
  const [resetBindingOpen, setResetBindingOpen] = useState(false);
  const [confirmBulkServer, setConfirmBulkServer] = useState(false);
  const [confirmMove, setConfirmMove] = useState<RecordConflict | null>(null);
  function changed(next: Settings) { setSettings(next); setDirty(true); onDirtyChange(true); setNotice(''); }
  async function run(action: () => Promise<unknown>) {
    setBusy(true); onBusyChange(true); setError(null); setNotice('');
    try { await action(); } catch (cause) { setError(cause); }
    finally { setBusy(false); onBusyChange(false); }
  }
  async function refreshConflicts() {
    setConflicts(await syncRequest<ConflictList>('conflicts', { paged: true }));
    setSelected(new Set());
    setVisibleCount(10);
    await client.invalidateQueries({ queryKey: ['sync-conflicts'] });
  }
  async function loadSettings() {
    setSettings(await syncRequest<Settings>('get'));
    await refreshConflicts();
  }
  useEffect(() => {
    if (!focusConflicts) return;
    focusPending.current = true;
    void run(loadSettings);
  }, [focusConflicts]);
  useEffect(() => {
    if (focusConflicts && focusPending.current && settings && !busy) {
      focusPending.current = false;
      conflictHeading.current?.focus();
      conflictHeading.current?.scrollIntoView?.({ block: 'start' });
    }
  }, [focusConflicts, Boolean(settings), busy]);
  async function loadArchive() {
    const next = await syncRequest<ConflictList>('conflicts.archive', { before: conflicts.next_archive });
    setConflicts(current => ({ ...current, archive: [...current.archive ?? [], ...next.archive ?? []], next_archive: next.next_archive }));
  }
  function recordParams(item: RecordConflict, choice: ConflictChoice) {
    return { kind: item.kind, id: item.id, local_hash: item.local_hash, choice };
  }
  async function applyFile(item: FileConflict, choice: ConflictChoice) {
    await syncRequest(item.asset ? 'assets.resolve' : 'diary.resolve', {
      id: item.id, choice, ...(item.conflict_version ? { conflict_version: item.conflict_version } : {}),
    });
  }
  async function resolveSelection(choice: ConflictChoice, confirm = false) {
    let successes = 0;
    let skipped = 0;
    const failures: string[] = [];
    async function apply(action: () => Promise<unknown>) {
      try { await action(); successes += 1; }
      catch (cause) { failures.push(normalizeError(cause).message); }
    }
    for (const item of conflicts.records) {
      if (!selected.has(recordKey(item))) continue;
      if (item.kind === 'move' && choice === 'local' && item.retry_allowed !== true) {
        skipped += 1;
        continue;
      }
      await apply(() => syncRequest('resolve', { ...recordParams(item, choice), ...(confirm && item.kind === 'move' ? { confirm } : {}) }));
    }
    for (const item of conflicts.files) {
      if (selected.has(fileKey(item))) await apply(() => applyFile(item, choice));
    }
    await refreshConflicts();
    await client.invalidateQueries();
    setNotice(`Применено: ${successes}. Ошибок: ${failures.length}. Требуют отдельного решения: ${skipped}.`);
    if (failures.length) setError(new Error(failures[0]));
  }
  async function resolveRecord(item: RecordConflict, choice: ConflictChoice, confirm = false) {
    try { await syncRequest('resolve', { ...recordParams(item, choice), ...(confirm ? { confirm } : {}) }); }
    catch (cause) {
      if (item.kind === 'move' && normalizeError(cause).code === 'CONFLICT') {
        await refreshConflicts();
      }
      throw cause;
    }
    await refreshConflicts(); await client.invalidateQueries();
    if (item.kind === 'move') {
      setNotice(choice === 'local'
        ? 'Перенос подготовлен к повторной отправке при синхронизации.'
        : 'Серверная версия группы принята. Локальные изменения доступны в архиве конфликтов.');
    } else if (item.kind === 'recurrence') {
      setNotice(choice === 'local'
        ? 'Выбор сохранён. Локальные изменения серии будут отправлены при следующей синхронизации.'
        : 'Серверная версия серии принята. Локальные варианты доступны в архиве конфликтов.');
    } else if (choice === 'local') {
      setNotice('Выбор сохранён. Нажмите «Синхронизировать базу», чтобы отправить локальную версию.');
    } else {
      setNotice(item.remote ? 'Серверная версия принята.' : 'Локальная запись удалена. Её версия доступна в архиве конфликтов.');
    }
  }
  async function synchronizeDatabase() {
    const result = await syncRequest<{ received: number; conflicts: number }>('database');
    setSettings(await syncRequest<Settings>('get'));
    await client.invalidateQueries(); await refreshConflicts();
    setNotice(`База синхронизирована. Получено изменений: ${result.received}; конфликтов: ${result.conflicts}.`);
  }
  async function resetBinding() {
    if (!settings?.server_id) return;
    const reset = await syncRequest<Settings>('reset_binding', { confirm: true, expected_server_id: settings.server_id });
    // Keep unsaved connection fields and the token draft when switching servers.
    setSettings(draft => dirty && draft ? { ...draft, server_id: reset.server_id } : reset);
    setConflicts(current => ({ ...current, records: [], files: [] })); setSelected(new Set()); await client.invalidateQueries({ queryKey: ['sync-conflicts'] }); setDeletions([]); setResetBindingOpen(false);
    setNotice(`Привязка сброшена. Локальная база сохранена. ${dirty ? 'Сохраните подключение к новому серверу, затем проверьте его и синхронизируйте базу с новым пустым сервером.' : 'Проверьте подключение к новому пустому серверу и синхронизируйте базу.'}`);
  }
  async function diary(ids: string[] = []) {
    const result = await syncRequest<DiaryResult>('diary', { confirm_deletions: ids });
    setDeletions(result.deletions); await refreshConflicts();
    setNotice(`Дневник: отправлено ${result.sent}, получено ${result.received}, конфликтов ${result.conflicts}.`);
    return result.conflicts === 0 && result.deletions.length === 0;
  }
  async function saveServerBackup(serverId: string) {
    const path = await chooseDatabaseFile('server-backup');
    if (!path) return;
    setSavingBackup(true);
    try {
      await syncRequest('server.backup', { server_id: serverId, path });
      setNotice('Резервная копия сервера сохранена.');
    } finally { setSavingBackup(false); }
  }
  async function loadImportOptions(serverId: string) {
    const result = await syncRequest<{ types: { id: string; name: string }[]; pending_diary_type?: string }>('diary.import.types', { server_id: serverId });
    const types = result.types;
    if (result.pending_diary_type && !types.some(type => type.id === result.pending_diary_type)) {
      types.push({ id: result.pending_diary_type, name: result.pending_diary_type });
    }
    setImportOptions({ ...result, serverId });
    setImportType(result.pending_diary_type ?? types.find(type => type.id === 'diary')?.id ?? types[0]?.id ?? '');
  }
  async function importTranscripts(serverId: string) {
    const result = await syncRequest<{ queued: number; skipped: number }>('diary.import', { server_id: serverId, diary_type: importType });
    setImportOptions(null);
    const queued = result.queued > 0 ? `Поставлено в очередь обработки: ${result.queued}.` : 'Новых расшифровок для обработки нет.';
    setNotice(`${queued} Пропущено: ${result.skipped}.`);
  }
  const locked = busy || disabled || processingBusy;
  const projects = client.getQueryData<ProjectsListResult>(['projects'])?.projects ?? [];
  const selectable = [...conflicts.records.filter(item => !item.blocked).map(recordKey), ...conflicts.files.map(fileKey)];
  function checkbox(key: string, label: string) {
    return <input type="checkbox" aria-label={label} checked={selected.has(key)} disabled={locked}
      onChange={event => {
        const next = new Set(selected);
        if (event.target.checked) next.add(key); else next.delete(key);
        setSelected(next);
      }} />;
  }
  function projectName(id: string) { return projects.find(project => project.project_id === id)?.name ?? id; }
  return <section className={`${styles.settingsSection} ${syncStyles.section}`} aria-label="Синхронизация устройств">
    <h3>Синхронизация устройств</h3>
    {!settings ? <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked} onClick={() => void run(loadSettings)}>Настроить синхронизацию</button> : <>
      <label className={syncStyles.fieldLabel}>Адрес и порт сервера<input aria-label="Адрес и порт сервера" className={syncStyles.input} value={settings.origin} placeholder="https://server.example:443" disabled={locked} onChange={event => changed({ ...settings, origin: event.target.value })} /></label>
      <label className={syncStyles.fieldLabel}>Ключ устройства<input aria-label="Ключ устройства" className={syncStyles.input} type="password" autoComplete="off" value={token} placeholder={settings.has_token ? 'Ключ сохранён. Оставьте пустым, чтобы сохранить его' : 'Ключ с ролью desktop'} disabled={locked} onChange={event => { setToken(event.target.value); setDirty(true); onDirtyChange(true); }} /></label>
      <details><summary tabIndex={-1}>Сертификат и локальная разработка</summary>
        <label className={syncStyles.fieldLabel}>Дополнительный CA (PEM)<textarea aria-label="Дополнительный CA (PEM)" className={syncStyles.textarea} rows={4} value={settings.ca_pem} disabled={locked} onChange={event => changed({ ...settings, ca_pem: event.target.value })} /></label>
        <label><input type="checkbox" checked={settings.allow_loopback_http} disabled={locked} onChange={event => changed({ ...settings, allow_loopback_http: event.target.checked })} />Разрешить HTTP только для localhost (разработка)</label>
      </details>
      <p className={styles.agentHint}>Папка дневника: {settings.diary_folder || 'не выбрана'}</p>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked} onClick={() => void run(async () => { const folder = await chooseProjectFolder(); if (folder) changed({ ...settings, diary_folder: folder }); })}>Выбрать папку дневника…</button>
      <div className={styles.databaseActions}>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || !dirty} onClick={() => void run(async () => { setSettings(await syncRequest<Settings>('save', { ...settings, token })); setToken(''); setDirty(false); onDirtyChange(processingDirty); setNotice('Настройки подключения сохранены.'); })}>Сохранить подключение</button>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(async () => { const result = await syncRequest<{ server_id: string }>('test'); setSettings(current => current ? { ...current, server_id: result.server_id } : current); await refreshConflicts(); setNotice('Подключение и ключ проверены.'); })}>Проверить подключение</button>
      </div>
      <div className={styles.databaseActions}>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(synchronizeDatabase)}>Синхронизировать базу</button>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token || !settings.diary_folder} onClick={() => void run(() => diary())}>Синхронизировать дневник</button>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || processingDirty || !settings.has_token} onClick={() => beforeRestore(() => void run(async () => { const path = await chooseDatabaseFile('create'); if (!path) return; await syncRequest('restore', { path }); const info = await changeDatabase('open', path, crypto.randomUUID()); await onDatabaseChanged(info); setNotice('Создана и открыта отдельная база с сервера.'); }))}>Создать базу с сервера…</button>
      </div>
      {settings.server_id && <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(() => saveServerBackup(settings.server_id!))}>Сохранить резервную копию сервера…</button>}
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(refreshConflicts)}>Обновить конфликты</button>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || processingDirty || !settings.server_id} onClick={() => setResetBindingOpen(true)}>Сбросить привязку к серверу…</button>
      <Dialog.Root open={resetBindingOpen} onOpenChange={open => { if (!locked) setResetBindingOpen(open); }}><Dialog.Portal>
        <Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog" onEscapeKeyDown={event => { if (locked) event.preventDefault(); }} onInteractOutside={event => { if (locked) event.preventDefault(); }}>
          <Dialog.Title className={styles.dialogTitle}>Подключить локальную базу к новому серверу?</Dialog.Title>
          <Dialog.Description className={styles.dialogDescription}>Прежняя привязка будет сброшена. Локальные пространства, задачи, база и настройки подключения сохранятся, включая несохранённые изменения. При следующей проверке подключения будет принят идентификатор нового сервера. Затем можно отправить локальную базу на новый пустой сервер. MP3 со старого сервера не переносятся. Синхронизация автоматически не запускается.</Dialog.Description>
          {Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
          <div className={styles.dialogActions}>
            <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked} onClick={() => setResetBindingOpen(false)}>Отмена</button>
            <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || processingDirty || !settings.server_id} onClick={() => void run(resetBinding)}>{busy ? 'Сбрасываем…' : 'Сбросить привязку'}</button>
          </div>
        </Dialog.Content>
      </Dialog.Portal></Dialog.Root>
      {deletions.length > 0 && <div role="alert"><p>Удалить с сервера {deletions.length} файлов, удалённых из локальной папки?</p><ul>{deletions.map(file => <li key={file.id}>{file.name}</li>)}</ul><button tabIndex={-1} type="button" disabled={locked} onClick={() => void run(() => diary(deletions.map(file => file.id)))}>Подтвердить удаление файлов</button><button tabIndex={-1} type="button" disabled={locked} onClick={() => setDeletions([])}>Не удалять</button></div>}
      <h4 ref={conflictHeading} tabIndex={-1}>Конфликты синхронизации</h4>
      {selectable.length > 0 && <div className={styles.databaseActions}>
        <label><input type="checkbox" checked={selected.size === selectable.length} disabled={locked}
          onChange={event => setSelected(new Set(event.target.checked ? selectable : []))} /> Выделить все</label>
        <span>Выбрано: {selected.size}</span>
        <button tabIndex={-1} type="button" disabled={locked || selected.size === 0} onClick={() => void run(() => resolveSelection('local'))}>Оставить локальные выбранные</button>
        <button tabIndex={-1} type="button" disabled={locked || selected.size === 0} onClick={() => {
          if (conflicts.records.some(item => selected.has(recordKey(item)) && item.kind === 'move' && item.accept_requires_confirmation)) {
            setConfirmBulkServer(true);
          } else void run(() => resolveSelection('server'));
        }}>Принять серверные выбранные</button>
      </div>}
      <Dialog.Root open={confirmBulkServer} onOpenChange={setConfirmBulkServer}>
        <Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog">
          <Dialog.Title className={styles.dialogTitle}>Принять серверные версии выбранных конфликтов?</Dialog.Title>
          <Dialog.Description className={styles.dialogDescription}>Для выбранных переносов решение применится ко всей группе задач. Локальные изменения групп останутся в архиве конфликтов.</Dialog.Description>
          <div className={styles.dialogActions}>
            <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => setConfirmBulkServer(false)}>Отмена</button>
            <button tabIndex={-1} type="button" className={styles.primary} onClick={() => {
              setConfirmBulkServer(false);
              void run(() => resolveSelection('server', true));
            }}>Принять выбранные версии</button>
          </div>
        </Dialog.Content></Dialog.Portal>
      </Dialog.Root>
      {conflicts.records.slice(0, visibleCount).map(item => {
        const recurrence = item.kind === 'recurrence';
        const move = item.kind === 'move';
        return <article key={`${item.kind}:${item.id}`}>
          {!item.blocked && checkbox(recordKey(item), `Выбрать конфликт ${item.id}`)}
          <h4>Конфликт: {conflictLabels[item.kind] ?? 'шаблон'}</h4>
          {recurrence && <p>{seriesTitle(item)}</p>}
          {move && <>
            {item.from && item.to && <p>{projectName(item.from)} → {projectName(item.to)}</p>}
            {item.message && <p>{item.message}</p>}
            {Boolean(item.queued_moves) && <p>Локальных переносов в группе: {item.queued_moves}</p>}
          </>}
          {item.reason === 'dependent_records' && <p>Изменения затрагивают связанные записи. Если выбор нарушает связи, сначала исправьте их или разрешите связанные конфликты.</p>}
          <details>
            <summary tabIndex={-1}>Сравнить версии</summary>
            <p>Локальная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{display(item.local)}</pre>
            <p>Серверная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{item.remote ? display(item.remote.value) : 'Записи на сервере нет'}</pre>
          </details>
          {item.blocked ? <p>{move ? 'Сначала разрешите конфликты связанных записей и обновите список.' : 'В серверной истории есть ошибка. Выбор версии недоступен.'}</p> : <>
            {recurrence && <p>Опубликованные выполнения сохраняются. Если одно повторение выполнено на двух устройствах, локальный вариант останется в архиве. При выборе серверной версии все ещё не отправленные выполнения этой серии останутся только в архиве.</p>}
            {move && <>
              {item.retry_allowed !== true && <p>{item.retry_reason || 'Безопасно повторить перенос сейчас нельзя.'}</p>}
              <p>Принятие серверной версии применится ко всей группе задач. Локальные изменения сохранятся в архиве конфликтов.</p>
            </>}
            <div className={styles.databaseActions}>
              <button tabIndex={-1} type="button" disabled={locked || (move && item.retry_allowed !== true)} onClick={() => void run(() => resolveRecord(item, 'local'))}>{move ? 'Повторить перенос всей группы' : recurrence ? 'Оставить локальную версию серии' : 'Оставить локальную'}</button>
              <button tabIndex={-1} type="button" disabled={locked} onClick={() => {
                if (move && item.accept_requires_confirmation) setConfirmMove(item);
                else void run(() => resolveRecord(item, 'server'));
              }}>{move ? 'Принять серверную версию группы' : recurrence ? 'Принять серверную версию серии' : item.remote ? 'Принять серверную' : 'Удалить локальную запись'}</button>
            </div>
          </>}
        </article>;
      })}
      <Dialog.Root open={Boolean(confirmMove)} onOpenChange={open => { if (!open) setConfirmMove(null); }}>
        <Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog">
          <Dialog.Title className={styles.dialogTitle}>Принять перенос с сервера?</Dialog.Title>
          <Dialog.Description className={styles.dialogDescription}>Не удалось проверить, что ссылки открывают те же файлы. Если принять перенос, ссылки могут открывать другие файлы. Архив конфликтов сохранит локальные данные задачи. Копии связанных файлов в архиве не создаются.</Dialog.Description>
          <div className={styles.databaseActions}>
            <Dialog.Close asChild><button tabIndex={-1} type="button" className={styles.secondary}>Отмена</button></Dialog.Close>
            <button tabIndex={-1} type="button" className={styles.primary} disabled={locked} onClick={() => {
              if (!confirmMove) return;
              setConfirmMove(null);
              void run(() => resolveRecord(confirmMove, 'server', true));
            }}>Принять перенос</button>
          </div>
        </Dialog.Content></Dialog.Portal>
      </Dialog.Root>
      {conflicts.files.slice(0, Math.max(0, visibleCount - conflicts.records.length)).map(item => <article key={fileKey(item)}>{checkbox(fileKey(item), `Выбрать конфликт ${item.name}`)}<h4>Конфликт дневника: {item.name}</h4><p>Серверная копия сохранена: {item.copy_name}</p>{item.path_conflict && <p>Путь занят другим файлом сервера. Локальная версия будет сохранена с новым именем; серверная останется отдельным файлом.</p>}{item.asset ? <p>Локальный файл и серверная копия сохранены для сравнения в папке дневника.</p> : <details><summary tabIndex={-1}>Сравнить версии</summary><p>Локальная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{item.local_text ?? 'Удалено'}</pre><p>Серверная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{item.current.text ?? 'Удалено'}</pre></details>}<div className={styles.databaseActions}>{(['local', 'server'] as const).map(choice => <button tabIndex={-1} key={choice} disabled={locked} onClick={() => void run(async () => { await applyFile(item, choice); await refreshConflicts(); setNotice('Конфликт дневника разрешён.'); })}>{choice === 'local' ? (item.path_conflict ? 'Сохранить локальную с новым именем' : 'Оставить локальную') : 'Принять серверную'}</button>)}</div></article>)}
      {conflicts.records.length + conflicts.files.length > visibleCount && <button tabIndex={-1} type="button" disabled={locked} onClick={() => setVisibleCount(current => current + 10)}>Показать ещё 10 конфликтов</button>}
      {([
        ['Архив конфликтов записей', conflicts.archive?.filter(item => item.kind !== 'recurrence')],
        ['Архив конфликтов повторений', conflicts.archive?.filter(item => item.kind === 'recurrence')],
      ] as const).map(([label, entries]) => entries && entries.length > 0 &&
        <section key={label} aria-label={label}>
          <h4>{label}</h4>
          {entries.map(item => <details key={item.archive_id}>
            <summary tabIndex={-1}>{archiveTitle(item)}{item.detected_at && <> · <time dateTime={item.detected_at}>{new Date(item.detected_at).toLocaleString('ru-RU')}</time></>}</summary>
            <pre style={{ whiteSpace: 'pre-wrap' }}>{display(item)}</pre>
          </details>)}
        </section>)}
      {conflicts.next_archive && <button tabIndex={-1} type="button" disabled={locked} onClick={() => void run(loadArchive)}>Загрузить ещё 10 из архива</button>}
      {settings.server_id && settings.diary_folder && <section aria-label="Импорт расшифровок">
        <h4>Импорт расшифровок</h4>
        <p className={styles.agentHint}>Поставьте в очередь сохранённые пары TXT и MP3, у которых ещё нет записи на сервере. Обработка начнётся с готового текста.</p>
        {importOptions?.serverId === settings.server_id ? <>
          {importOptions.pending_diary_type && <p>Повторите отправку, чтобы получить подтверждение предыдущего импорта.</p>}
          {importOptions.types.length === 0 ? <p>На сервере нет включённых типов записей.</p> : <label className={syncStyles.fieldLabel}>Тип для записей без категории
            <select className={syncStyles.input} value={importType} disabled={locked || Boolean(importOptions.pending_diary_type)} onChange={event => setImportType(event.target.value)}>
              {importOptions.types.map(type => <option key={type.id} value={type.id}>{type.name}</option>)}
            </select>
          </label>}
          <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || processingDirty || !settings.has_token || !importType} onClick={() => void run(() => importTranscripts(settings.server_id!))}>Отправить в обработку</button>
          <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked} onClick={() => setImportOptions(null)}>Отмена</button>
        </> : <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || processingDirty || !settings.has_token} onClick={() => void run(() => loadImportOptions(settings.server_id!))}>Обработать существующие расшифровки…</button>}
      </section>}
      {settings.server_id && <DiaryReprocess key={JSON.stringify([settings.server_id, settings.diary_folder])} serverId={settings.server_id} disabled={locked || dirty || processingDirty || !settings.has_token || !settings.diary_folder} onBusyChange={next => { setProcessingBusy(next); onBusyChange(busy || next); }} onSyncDiary={() => diary()} />}
      {settings.server_id && <ProcessingSettings key={settings.server_id} serverId={settings.server_id} disabled={locked || dirty} onDirtyChange={next => { setProcessingDirty(next); onDirtyChange(dirty || next); }} onBusyChange={next => { setProcessingBusy(next); onBusyChange(busy || next); }} />}
    </>}
    {busy && <p role="status">{savingBackup ? 'Сохраняем резервную копию сервера…' : 'Синхронизация…'}</p>}
    {notice && <p role="status">{notice}</p>}
    {Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
  </section>;
}
