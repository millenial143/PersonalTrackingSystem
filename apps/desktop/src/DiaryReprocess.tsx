import { useRef, useState } from 'react';
import { chooseDiaryTranscript, normalizeError, syncRequest } from './bridge';
import styles from './App.module.css';
import syncStyles from './SyncSettings.module.css';

type RecordingStatus = { id: string; state: string; error?: { message?: string; retryable?: boolean } | null };
type RecordingResponse = { recording: RecordingStatus };

const uuid = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
const validId = new RegExp(`^${uuid}$`, 'i');
const transcriptName = new RegExp(`^(${uuid})\\.txt$`, 'i');
const stateLabels: Readonly<Record<string, string>> = {
  accepted: 'В очереди',
  transcribed: 'В очереди на обработку текста',
  processing: 'Текст обрабатывается',
  transcribing: 'Аудио расшифровывается',
  ready: 'Результат готов на сервере',
  failed: 'Обработка завершилась ошибкой',
};

export function DiaryReprocess({ serverId, disabled, onBusyChange, onSyncDiary }: {
  serverId: string; disabled: boolean; onBusyChange: (busy: boolean) => void;
  onSyncDiary: () => Promise<boolean>;
}) {
  const [id, setId] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [status, setStatus] = useState<RecordingStatus | null>(null);
  const [syncResult, setSyncResult] = useState('');
  const attempt = useRef<{ recording_id: string; request_id: string } | null>(null);
  const retryAttempt = useRef<{ recording_id: string; request_id: string } | null>(null);
  const recordingId = id.trim().toLowerCase();
  const valid = validId.test(recordingId);
  function changeId(next: string) {
    setId(next); setError(null); setStatus(null); setSyncResult('');
  }
  async function run(action: () => Promise<void>) {
    if (busy || disabled) return;
    setBusy(true); onBusyChange(true); setError(null);
    try {
      await action();
    } catch (cause) { setError(cause); }
    finally { setBusy(false); onBusyChange(false); }
  }
  async function choose() {
    const name = await chooseDiaryTranscript();
    if (name === null) return;
    const match = transcriptName.exec(name);
    if (!match) {
      changeId('');
      throw new Error('Выберите TXT-файл, имя которого совпадает с UUID записи.');
    }
    changeId(match[1].toLowerCase());
  }
  async function send() {
    if (!valid) return;
    if (attempt.current?.recording_id !== recordingId) attempt.current = { recording_id: recordingId, request_id: crypto.randomUUID() };
    setStatus(null);
    setSyncResult('');
    const result = await syncRequest<RecordingResponse>('diary.reprocess', { ...attempt.current, server_id: serverId });
    attempt.current = null;
    setStatus(result.recording);
  }
  async function refresh() {
    if (!valid) return;
    try {
      const result = await syncRequest<RecordingResponse>('diary.reprocess_status', { recording_id: recordingId, server_id: serverId });
      setStatus(result.recording);
      if (result.recording.state !== 'ready') setSyncResult('');
    } catch (cause) {
      setStatus(null);
      setSyncResult('');
      throw cause;
    }
  }
  async function retry() {
    if (!valid || status?.state !== 'failed') return;
    if (retryAttempt.current?.recording_id !== recordingId) retryAttempt.current = { recording_id: recordingId, request_id: crypto.randomUUID() };
    const result = await syncRequest<RecordingResponse>('diary.reprocess_retry', { ...retryAttempt.current, server_id: serverId });
    retryAttempt.current = null;
    setStatus(result.recording);
  }
  return <section aria-label="Повторная обработка дневника">
    <h4>Повторная обработка дневника</h4>
    <p className={styles.agentHint}>Выберите TXT-файл расшифровки или укажите UUID вручную. После успешной обработки прежняя заметка сохранится в Old_pages.</p>
    <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled || busy} onClick={() => void run(choose)}>Выбрать файл расшифровки…</button>
    <label className={syncStyles.fieldLabel}>UUID записи<input className={syncStyles.input} value={id} placeholder="xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx" disabled={disabled || busy} onChange={event => changeId(event.target.value)} /></label>
    <div className={styles.databaseActions}>
      {status?.state === 'failed'
        ? <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled || busy} onClick={() => void run(retry)}>Повторить попытку</button>
        : <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled || busy || !valid} onClick={() => void run(send)}>Обработать повторно</button>}
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled || busy || !valid} onClick={() => void run(refresh)}>Проверить статус записи</button>
      {status?.state === 'ready' && <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled || busy} onClick={() => void run(async () => {
        setSyncResult('');
        const complete = await onSyncDiary();
        setSyncResult(complete ? 'Синхронизация дневника завершена. Откройте папку дневника, чтобы посмотреть результат.' : 'Для завершения синхронизации проверьте конфликты и удалённые файлы в настройках.');
      })}>Получить результат в дневник</button>}
    </div>
    {busy && <p role="status">Выполняем действие…</p>}
    {status && <p role="status">
      {status.error?.retryable ? 'Обработка прервалась. Сервер повторит попытку.' : Object.hasOwn(stateLabels, status.state) ? stateLabels[status.state] : 'Состояние записи неизвестно'}
      {status.error?.message && <>{' '}{status.error.message}</>}
    </p>}
    {syncResult && <p role="status">{syncResult}</p>}
    {Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
  </section>;
}
