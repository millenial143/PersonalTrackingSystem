import { useEffect, useRef, useState } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { deleteTask, getTask, normalizeError } from './bridge';
import type { TaskView } from './bridge';
import styles from './App.module.css';
import controls from './TaskControls.module.css';

/** Confirmation captures a version. A conflict requires another explicit confirmation. */
export function DeleteTaskDialog({ view, hasDraft = false, onCancel, onDeleted, onBusyChange }: {
  view: TaskView; hasDraft?: boolean; onCancel: () => void; onDeleted: () => void; onBusyChange?: (busy: boolean) => void;
}) {
  const client = useQueryClient();
  const [snapshot, setSnapshot] = useState(view);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<unknown>(null);
  const attempts = useRef(new Map<string, string>());
  const mutation = useMutation({
    mutationFn: () => {
      const requestId = attempts.current.get(snapshot.etag) ?? crypto.randomUUID();
      attempts.current.set(snapshot.etag, requestId);
      return deleteTask(snapshot, requestId);
    },
    onSuccess: async deleted => {
      await client.cancelQueries({ queryKey: ['task', deleted.task.project_id, deleted.task.id], exact: true });
      client.setQueryData(['task', deleted.task.project_id, deleted.task.id], deleted);
      await client.resetQueries({ queryKey: ['tasks', deleted.task.project_id], exact: true });
      await client.invalidateQueries({ queryKey: ['dashboard'] });
      onDeleted();
    },
  });
  const busy = mutation.isPending || refreshing;
  useEffect(() => { onBusyChange?.(busy); return () => onBusyChange?.(false); }, [busy, onBusyChange]);
  const error = mutation.error ? normalizeError(mutation.error) : null;
  async function refresh() {
    setRefreshing(true); setRefreshError(null);
    try { setSnapshot(await getTask(snapshot.task.project_id, snapshot.task.id)); mutation.reset(); }
    catch (cause) { setRefreshError(cause); }
    finally { setRefreshing(false); }
  }
  const writable = snapshot.availability === 'available' && !snapshot.task.deleted_at;
  return <Dialog.Root open onOpenChange={open => { if (!open && !busy) onCancel(); }}><Dialog.Portal>
    <Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog">
      <Dialog.Title className={styles.dialogTitle}>Удалить задачу?</Dialog.Title>
      <Dialog.Description className={styles.dialogDescription}>«{snapshot.task.title}» будет перемещена в корзину. Подзадачи не удаляются.{hasDraft ? ' Несохранённые изменения и черновик новой подзадачи будут потеряны.' : ''}</Dialog.Description>
      {!writable && <p className={styles.warning}>Задача уже удалена или недоступна для записи.</p>}
      {error && <div role="alert" className={styles.error}><p>{error.message}</p>{error.code === 'CONFLICT' && <><p>Обновите версию задачи и подтвердите удаление заново.</p><button tabIndex={-1} type="button" className={styles.secondary} disabled={busy} onClick={() => void refresh()}>Обновить версию задачи</button></>}</div>}
      {Boolean(refreshError) && <p className={styles.error} role="alert">{normalizeError(refreshError).message}</p>}
      <div className={styles.dialogActions}>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={busy} onClick={onCancel}>Отмена</button>
        <button tabIndex={-1} type="button" className={controls.deleteButton} disabled={busy || !writable || error?.code === 'CONFLICT'} onClick={() => mutation.mutate()}>{busy ? 'Удаляем…' : 'Удалить задачу'}</button>
      </div>
    </Dialog.Content>
  </Dialog.Portal></Dialog.Root>;
}
