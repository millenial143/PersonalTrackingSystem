import { useState } from 'react';
import { normalizeError, syncRequest } from './bridge';
import styles from './App.module.css';
import syncStyles from './SyncSettings.module.css';
export type DiaryType = { id: string; name: string; enabled: boolean; append_date: boolean; correct_prompt: string; themes_prompt: string; title_prompt: string; metadata_prompt?: string };
export type ProcessingConfig = { schema_version: 2; task_prompt: string; diary_types: DiaryType[] };
type State = { server_id: string; config: ProcessingConfig | null; etag: string | null; local_hash: string; pending: boolean; conflict: { etag: string; config: ProcessingConfig } | null };
export function ProcessingSettings({ serverId, disabled, onDirtyChange, onBusyChange }: { serverId: string; disabled: boolean; onDirtyChange: (dirty: boolean) => void; onBusyChange: (busy: boolean) => void }) {
  const [state, setState] = useState<State | null>(null);
  const [draft, setDraft] = useState<ProcessingConfig | null>(null);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState('');
  const locked = disabled || busy;
  function adopt(next: State) { if (next.server_id !== serverId) throw new Error('Изменилась привязка сервера. Откройте настройки заново.'); setState(next); setDraft(next.config); setDirty(false); onDirtyChange(false); }
  function edit(next: ProcessingConfig) { setDraft(next); setDirty(true); onDirtyChange(true); setNotice(''); }
  async function run(action: () => Promise<void>) { setBusy(true); onBusyChange(true); setError(null); try { await action(); } catch (cause) { setError(cause); } finally { setBusy(false); onBusyChange(false); } }
  function updateType(index: number, patch: Partial<DiaryType>) { if (draft) edit({ ...draft, diary_types: draft.diary_types.map((type, i) => i === index ? { ...type, ...patch } : type) }); }
  async function load() { const cached = await syncRequest<State>('processing.get'); adopt(cached); if (!cached.config) adopt(await syncRequest<State>('processing.sync')); }
  return <section aria-label="Настройки обработки"><h4>Типы и промпты обработки</h4>
    {!state ? <button tabIndex={-1} className={styles.secondary} disabled={locked} onClick={() => void run(load)}>Открыть настройки обработки</button> : <>
      <p className={styles.agentHint}>Промпты применяются к следующим попыткам обработки. Готовые заметки сохраняются. Отключённые типы доступны для уже принятых записей. Промпт — до 32 KiB UTF-8, название типа — до 100 символов.</p>
      <p className={styles.agentHint}>Для новых промптов дневника Phi4 сначала исправляет текст, затем возвращает заголовок и темы одним ответом JSON. Введите {'{text}'} для текста, {'{category}'} для типа записи и {'{themes}'} для каталога в промпте заголовка и тем. Сохранённые отдельные промпты тем и заголовка продолжают работать по прежнему формату.</p>
      {state.pending && <p role="status">Есть локальные настройки, ожидающие отправки на сервер.</p>}
      {state.conflict && <div role="alert"><p>Настройки на сервере изменились. Сравните версии и выберите, какую сохранить. При выборе локальных настроек новые типы с сервера и их промпты сохранятся.</p><details><summary tabIndex={-1}>Сравнить настройки обработки</summary><p>Локальные</p><pre style={{ whiteSpace: 'pre-wrap' }}>{JSON.stringify(state.config, null, 2)}</pre><p>Серверные</p><pre style={{ whiteSpace: 'pre-wrap' }}>{JSON.stringify(state.conflict.config, null, 2)}</pre></details>
        {(['local', 'server'] as const).map(choice => <button tabIndex={-1} key={choice} disabled={locked || dirty} onClick={() => void run(async () => { adopt(await syncRequest<State>('processing.resolve', { server_id: serverId, local_hash: state.local_hash, choice })); })}>{choice === 'local' ? 'Оставить локальные настройки' : 'Принять серверные настройки'}</button>)}
      </div>}
      {draft && <fieldset disabled={locked || Boolean(state.conflict)} style={{ border: 0, padding: 0, minWidth: 0 }}>
        <label className={syncStyles.fieldLabel}>Промпт задач<textarea aria-label="Промпт задач" className={syncStyles.textarea} rows={6} value={draft.task_prompt} onChange={event => edit({ ...draft, task_prompt: event.target.value })} /></label>
        {draft.diary_types.map((type, index) => <details key={index}><summary tabIndex={-1}>{type.name || type.id || 'Новый тип'}{!type.enabled ? ' (отключён)' : ''}</summary>
          <label className={syncStyles.fieldLabel}>ID типа<input aria-label={`ID типа ${index + 1}`} className={syncStyles.input} value={type.id} readOnly /></label>
          <label className={syncStyles.fieldLabel}>Название типа<input aria-label={`Название типа ${index + 1}`} className={syncStyles.input} value={type.name} onChange={event => updateType(index, { name: event.target.value })} /></label>
          <label><input type="checkbox" aria-label={`Тип включён ${index + 1}`} checked={type.enabled} onChange={event => updateType(index, { enabled: event.target.checked })} />Доступен для новых записей</label>
          <label><input type="checkbox" aria-label={`Дата в названии ${index + 1}`} checked={type.append_date} onChange={event => updateType(index, { append_date: event.target.checked })} />Добавлять дату в название заметки</label>
          <label className={syncStyles.fieldLabel}>Промпт исправления текста<textarea aria-label={`Промпт исправления ${index + 1}`} className={syncStyles.textarea} rows={6} value={type.correct_prompt} onChange={event => updateType(index, { correct_prompt: event.target.value })} /></label>
          {type.metadata_prompt !== undefined ?
            <label className={syncStyles.fieldLabel}>Промпт заголовка и тем (JSON)<textarea aria-label={`Промпт заголовка и тем ${index + 1}`} className={syncStyles.textarea} rows={6} value={type.metadata_prompt} onChange={event => updateType(index, { metadata_prompt: event.target.value })} /></label> :
            <>
          <label className={syncStyles.fieldLabel}>Промпт тем (&lt;theme&gt;…&lt;/theme&gt;)<textarea aria-label={`Промпт тем ${index + 1}`} className={syncStyles.textarea} rows={6} value={type.themes_prompt} onChange={event => updateType(index, { themes_prompt: event.target.value })} /></label>
          <label className={syncStyles.fieldLabel}>Промпт названия (обычный текст)<textarea aria-label={`Промпт названия ${index + 1}`} className={syncStyles.textarea} rows={6} value={type.title_prompt} onChange={event => updateType(index, { title_prompt: event.target.value })} /></label>
            </>
          }
        </details>)}
        <button tabIndex={-1} className={styles.secondary} disabled={draft.diary_types.length >= 64} onClick={() => edit({ ...draft, diary_types: [...draft.diary_types, { ...(draft.diary_types.find(type => type.metadata_prompt !== undefined) ?? draft.diary_types[0]), id: `type_${crypto.randomUUID().replaceAll('-', '')}`, name: 'Новый тип', enabled: true, append_date: false }] })}>Добавить тип</button>
      </fieldset>}
      <div className={styles.databaseActions}>
        <button tabIndex={-1} className={styles.secondary} disabled={locked || !dirty || Boolean(state.conflict)} onClick={() => void run(async () => { adopt(await syncRequest<State>('processing.save', { server_id: serverId, local_hash: state.local_hash, config: draft })); setNotice('Настройки сохранены на устройстве. Автосинхронизация отправит их на сервер.'); })}>Сохранить настройки обработки</button>
        <button tabIndex={-1} className={styles.secondary} disabled={locked || dirty} onClick={() => void run(async () => { adopt(await syncRequest<State>('processing.sync')); })}>Синхронизировать настройки обработки</button>
        <button tabIndex={-1} className={styles.secondary} disabled={locked || !dirty} onClick={() => { setDraft(state.config); setDirty(false); onDirtyChange(false); }}>Отменить правки обработки</button>
      </div>
    </>}
    {busy && <p role="status">Получаем настройки обработки…</p>}{notice && <p role="status">{notice}</p>}{Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
  </section>;
}
