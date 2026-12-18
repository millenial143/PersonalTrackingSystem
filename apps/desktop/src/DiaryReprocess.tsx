import { useRef, useState } from 'react';
import { normalizeError, syncRequest } from './bridge';
import styles from './App.module.css';
import syncStyles from './SyncSettings.module.css';

export function DiaryReprocess({ serverId, disabled, onBusyChange }: { serverId: string; disabled: boolean; onBusyChange: (busy: boolean) => void }) {
  const [id, setId] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState('');
  const attempt = useRef<{ recording_id: string; request_id: string } | null>(null);
  const recordingId = id.trim().toLowerCase();
  const valid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(recordingId);
  async function send() {
    if (!valid || busy || disabled) return;
    if (attempt.current?.recording_id !== recordingId) attempt.current = { recording_id: recordingId, request_id: crypto.randomUUID() };
    setBusy(true); onBusyChange(true); setError(null); setNotice('');
    try {
      await syncRequest('diary.reprocess', { ...attempt.current, server_id: serverId });
      attempt.current = null;
      setNotice('Запись поставлена в очередь повторной обработки без Whisper. После успеха прежний Markdown-файл сохранится в Old_pages. Нажмите «Синхронизировать дневник», чтобы получить результат.');
    } catch (cause) { setError(cause); }
    finally { setBusy(false); onBusyChange(false); }
  }
  return <section aria-label="Повторная обработка дневника">
    <h4>Повторная обработка дневника</h4>
    <p className={styles.agentHint}>Укажите UUID из имени TXT-файла без расширения. Сначала приложение отправит изменения дневника на сервер. Прежняя заметка заменится только после успешной обработки сохранённой расшифровки.</p>
    <label className={syncStyles.fieldLabel}>UUID записи<input aria-label="UUID записи" className={syncStyles.input} value={id} placeholder="xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx" disabled={disabled || busy} onChange={event => { setId(event.target.value); setError(null); setNotice(''); }} /></label>
    <button type="button" className={styles.secondary} disabled={disabled || busy || !valid} onClick={() => void send()}>{busy ? 'Отправляем на обработку…' : 'Обработать повторно'}</button>
    {notice && <p role="status">{notice}</p>}
    {Boolean(error) && <p role="alert" className={styles.error}>{normalizeError(error).message}</p>}
  </section>;
}
