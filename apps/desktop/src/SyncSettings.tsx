import { useState } from 'react';
import { ProcessingSettings } from './ProcessingSettings';
import { DiaryReprocess } from './DiaryReprocess';
import * as Dialog from '@radix-ui/react-dialog';
import { useQueryClient } from '@tanstack/react-query';
import { changeDatabase, chooseDatabaseFile, chooseProjectFolder, normalizeError, syncRequest } from './bridge';
import type { DatabaseInfo } from '../../../packages/contracts';
import styles from './App.module.css';
import syncStyles from './SyncSettings.module.css';

type Settings = { origin: string; has_token: boolean; ca_pem: string; server_id: string | null; diary_folder: string; allow_loopback_http: boolean };
type RecordConflict = { kind: string; id: string; local: unknown; local_hash: string; remote: { value: unknown }; blocked?: boolean };
type FileConflict = { id: string; name: string; local_text: string | null; current: { text: string | null }; copy_name: string; asset?: boolean; path_conflict?: boolean };
type ArchivedConflict = { archive_id: string; id: string; local: unknown; remote: RecordConflict['remote']; detected_at?: string };
type ConflictList = { records: RecordConflict[]; files: FileConflict[]; archive?: ArchivedConflict[] };
type ConflictChoice = 'local' | 'server';
type DiaryResult = { sent: number; received: number; conflicts: number; deletions: { id: string; name: string }[] };

const conflictLabels: Record<string, string> = { task: 'задача', project: 'проект', order: 'порядок задач', recurrence: 'повторяющаяся задача' };

function seriesTitle({ id, local, remote }: Pick<RecordConflict, 'id' | 'local' | 'remote'>): string {
  for (const value of [local, remote.value]) {
    const records = value as Record<string, { title?: unknown } | null> | null;
    const title = records?.[`task:${id}`]?.title;
    if (typeof title === 'string' && title) return title;
  }
  return id;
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

export function SyncSettings({ disabled = false, onBusyChange, onDirtyChange, onDatabaseChanged, beforeRestore }: {
  disabled?: boolean; onBusyChange: (busy: boolean) => void; onDirtyChange: (dirty: boolean) => void;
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
  const [deletions, setDeletions] = useState<DiaryResult['deletions']>([]);
  const [resetBindingOpen, setResetBindingOpen] = useState(false);
  function changed(next: Settings) { setSettings(next); setDirty(true); onDirtyChange(true); setNotice(''); }
  async function run(action: () => Promise<void>) {
    setBusy(true); onBusyChange(true); setError(null); setNotice('');
    try { await action(); } catch (cause) { setError(cause); }
    finally { setBusy(false); onBusyChange(false); }
  }
  async function refreshConflicts() { setConflicts(await syncRequest<ConflictList>('conflicts')); }
  async function resolveRecord(item: RecordConflict, choice: ConflictChoice) {
    await syncRequest('resolve', { kind: item.kind, id: item.id, local_hash: item.local_hash, choice });
    await refreshConflicts(); await client.invalidateQueries();
    if (item.kind === 'recurrence') {
      setNotice(choice === 'local'
        ? 'Выбор сохранён. Локальные изменения серии будут отправлены при следующей синхронизации.'
        : 'Серверная версия серии принята. Локальные варианты доступны в архиве конфликтов.');
    } else {
      setNotice('Выбор сохранён. Нажмите «Синхронизировать базу», чтобы отправить локальную версию.');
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
    setConflicts(current => ({ ...current, records: [], files: [] })); setDeletions([]); setResetBindingOpen(false);
    setNotice(`Привязка сброшена. Локальная база сохранена. ${dirty ? 'Сохраните подключение к новому серверу, затем проверьте его и синхронизируйте базу с новым пустым сервером.' : 'Проверьте подключение к новому пустому серверу и синхронизируйте базу.'}`);
  }
  async function diary(ids: string[] = []) {
    const result = await syncRequest<DiaryResult>('diary', { confirm_deletions: ids });
    setDeletions(result.deletions); await refreshConflicts();
    setNotice(`Дневник: отправлено ${result.sent}, получено ${result.received}, конфликтов ${result.conflicts}.`);
  }
  const locked = busy || disabled || processingBusy;
  return <section className={`${styles.settingsSection} ${syncStyles.section}`} aria-label="Синхронизация устройств">
    <h3>Синхронизация устройств</h3>
    {!settings ? <button type="button" className={styles.secondary} disabled={locked} onClick={() => void run(async () => { setSettings(await syncRequest<Settings>('get')); await refreshConflicts(); })}>Настроить синхронизацию</button> : <>
      <label className={syncStyles.fieldLabel}>Адрес и порт сервера<input aria-label="Адрес и порт сервера" className={syncStyles.input} value={settings.origin} placeholder="https://server.example:443" disabled={locked} onChange={event => changed({ ...settings, origin: event.target.value })} /></label>
      <label className={syncStyles.fieldLabel}>Ключ устройства<input aria-label="Ключ устройства" className={syncStyles.input} type="password" autoComplete="off" value={token} placeholder={settings.has_token ? 'Ключ сохранён. Оставьте пустым, чтобы сохранить его' : 'Ключ с ролью desktop'} disabled={locked} onChange={event => { setToken(event.target.value); setDirty(true); onDirtyChange(true); }} /></label>
      <details><summary>Сертификат и локальная разработка</summary>
        <label className={syncStyles.fieldLabel}>Дополнительный CA (PEM)<textarea aria-label="Дополнительный CA (PEM)" className={syncStyles.textarea} rows={4} value={settings.ca_pem} disabled={locked} onChange={event => changed({ ...settings, ca_pem: event.target.value })} /></label>
        <label><input type="checkbox" checked={settings.allow_loopback_http} disabled={locked} onChange={event => changed({ ...settings, allow_loopback_http: event.target.checked })} />Разрешить HTTP только для localhost (разработка)</label>
      </details>
      <p className={styles.agentHint}>Папка дневника: {settings.diary_folder || 'не выбрана'}</p>
      <button type="button" className={styles.secondary} disabled={locked} onClick={() => void run(async () => { const folder = await chooseProjectFolder(); if (folder) changed({ ...settings, diary_folder: folder }); })}>Выбрать папку дневника…</button>
      <div className={styles.databaseActions}>
        <button type="button" className={styles.secondary} disabled={locked || !dirty} onClick={() => void run(async () => { setSettings(await syncRequest<Settings>('save', { ...settings, token })); setToken(''); setDirty(false); onDirtyChange(processingDirty); setNotice('Настройки подключения сохранены.'); })}>Сохранить подключение</button>
        <button type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(async () => { const result = await syncRequest<{ server_id: string }>('test'); setSettings(current => current ? { ...current, server_id: result.server_id } : current); await refreshConflicts(); setNotice('Подключение и ключ проверены.'); })}>Проверить подключение</button>
      </div>
      <div className={styles.databaseActions}>
        <button type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(synchronizeDatabase)}>Синхронизировать базу</button>
        <button type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token || !settings.diary_folder} onClick={() => void run(() => diary())}>Синхронизировать дневник</button>
        <button type="button" className={styles.secondary} disabled={locked || dirty || processingDirty || !settings.has_token} onClick={() => beforeRestore(() => void run(async () => { const path = await chooseDatabaseFile('create'); if (!path) return; await syncRequest('restore', { path }); const info = await changeDatabase('open', path, crypto.randomUUID()); await onDatabaseChanged(info); setNotice('Создана и открыта отдельная база с сервера.'); }))}>Создать базу с сервера…</button>
      </div>
      <button type="button" className={styles.secondary} disabled={locked || dirty || !settings.has_token} onClick={() => void run(refreshConflicts)}>Обновить конфликты</button>
      <button type="button" className={styles.secondary} disabled={locked || processingDirty || !settings.server_id} onClick={() => setResetBindingOpen(true)}>Сбросить привязку к серверу…</button>
      <Dialog.Root open={resetBindingOpen} onOpenChange={open => { if (!locked) setResetBindingOpen(open); }}><Dialog.Portal>
        <Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog" onEscapeKeyDown={event => { if (locked) event.preventDefault(); }} onInteractOutside={event => { if (locked) event.preventDefault(); }}>
          <Dialog.Title className={styles.dialogTitle}>Подключить локальную базу к новому серверу?</Dialog.Title>
          <Dialog.Description className={styles.dialogDescription}>Прежняя привязка будет сброшена. Локальные проекты, задачи, база и настройки подключения сохранятся, включая несохранённые изменения. При следующей проверке подключения будет принят идентификатор нового сервера. Затем можно отправить локальную базу на новый пустой сервер. MP3 со старого сервера не переносятся. Синхронизация автоматически не запускается.</Dialog.Description>
          {Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
          <div className={styles.dialogActions}>
            <button type="button" className={styles.secondary} disabled={locked} onClick={() => setResetBindingOpen(false)}>Отмена</button>
            <button type="button" className={styles.secondary} disabled={locked || processingDirty || !settings.server_id} onClick={() => void run(resetBinding)}>{busy ? 'Сбрасываем…' : 'Сбросить привязку'}</button>
          </div>
        </Dialog.Content>
      </Dialog.Portal></Dialog.Root>
      {deletions.length > 0 && <div role="alert"><p>Удалить с сервера {deletions.length} файлов, удалённых из локальной папки?</p><ul>{deletions.map(file => <li key={file.id}>{file.name}</li>)}</ul><button type="button" disabled={locked} onClick={() => void run(() => diary(deletions.map(file => file.id)))}>Подтвердить удаление файлов</button><button type="button" disabled={locked} onClick={() => setDeletions([])}>Не удалять</button></div>}
      {conflicts.records.map(item => {
        const recurrence = item.kind === 'recurrence';
        return <article key={`${item.kind}:${item.id}`}>
          <h4>Конфликт: {conflictLabels[item.kind] ?? 'шаблон'}</h4>
          {recurrence && <p>{seriesTitle(item)}</p>}
          <details>
            <summary>Сравнить версии</summary>
            <p>Локальная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{display(item.local)}</pre>
            <p>Серверная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{display(item.remote.value)}</pre>
          </details>
          {item.blocked ? <p>В серверной истории есть ошибка. Выбор версии недоступен.</p> : <>
            {recurrence && <p>Опубликованные выполнения сохраняются. Если одно повторение выполнено на двух устройствах, локальный вариант останется в архиве. При выборе серверной версии все ещё не отправленные выполнения этой серии останутся только в архиве.</p>}
            <div className={styles.databaseActions}>
              <button type="button" disabled={locked} onClick={() => void run(() => resolveRecord(item, 'local'))}>{recurrence ? 'Оставить локальную версию серии' : 'Оставить локальную'}</button>
              <button type="button" disabled={locked} onClick={() => void run(() => resolveRecord(item, 'server'))}>{recurrence ? 'Принять серверную версию серии' : 'Принять серверную'}</button>
            </div>
          </>}
        </article>;
      })}
      {conflicts.files.map(item => <article key={item.id}><h4>Конфликт дневника: {item.name}</h4><p>Серверная копия сохранена: {item.copy_name}</p>{item.path_conflict && <p>Путь занят другим файлом сервера. Локальная версия будет сохранена с новым именем; серверная останется отдельным файлом.</p>}{item.asset ? <p>Локальный файл и серверная копия сохранены для сравнения в папке дневника.</p> : <details><summary>Сравнить версии</summary><p>Локальная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{item.local_text ?? 'Удалено'}</pre><p>Серверная</p><pre style={{ whiteSpace: 'pre-wrap' }}>{item.current.text ?? 'Удалено'}</pre></details>}<div className={styles.databaseActions}>{(['local', 'server'] as const).map(choice => <button key={choice} disabled={locked} onClick={() => void run(async () => { await syncRequest(item.asset ? 'assets.resolve' : 'diary.resolve', { id: item.id, choice }); await refreshConflicts(); setNotice('Конфликт дневника разрешён.'); })}>{choice === 'local' ? (item.path_conflict ? 'Сохранить локальную с новым именем' : 'Оставить локальную') : 'Принять серверную'}</button>)}</div></article>)}
      {Boolean(conflicts.archive?.length) && <section aria-label="Архив конфликтов повторений">
        <h4>Архив конфликтов повторений</h4>
        <p>Снимки версий хранятся в этой базе и доступны для просмотра.</p>
        {conflicts.archive?.map(item => <details key={item.archive_id}>
          <summary>{seriesTitle(item)}{item.detected_at && <> · <time dateTime={item.detected_at}>{new Date(item.detected_at).toLocaleString('ru-RU')}</time></>}</summary>
          <pre style={{ whiteSpace: 'pre-wrap' }}>{display(item)}</pre>
        </details>)}
      </section>}
      {settings.server_id && <DiaryReprocess key={`reprocess-${settings.server_id}`} serverId={settings.server_id} disabled={locked || dirty || processingDirty || !settings.has_token || !settings.diary_folder} onBusyChange={next => { setProcessingBusy(next); onBusyChange(busy || next); }} />}
      {settings.server_id && <ProcessingSettings key={settings.server_id} serverId={settings.server_id} disabled={locked || dirty} onDirtyChange={next => { setProcessingDirty(next); onDirtyChange(dirty || next); }} onBusyChange={next => { setProcessingBusy(next); onBusyChange(busy || next); }} />}
    </>}
    {busy && <p role="status">Синхронизация…</p>}
    {notice && <p role="status">{notice}</p>}
    {Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
  </section>;
}
