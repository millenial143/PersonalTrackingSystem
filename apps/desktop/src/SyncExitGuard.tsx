import { useEffect, useRef, useState, type ReactNode } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { useQueryClient } from '@tanstack/react-query';
import { isDesktop, normalizeError, setTrayExitReady, syncRequest } from './bridge';
import { NativeCloseManagedContext, useCardWindowClose } from './cardWindowClose';
import styles from './App.module.css';
import { SettingsLeaveContext, type SettingsLeaveGuard } from './settingsLeave';

/** Wait for the acknowledged server exchange after the active card has flushed. */
export function SyncExitGuard({ children, requestLeave, pendingWrites = false }: { children: ReactNode; requestLeave: (action: () => void) => void; pendingWrites?: boolean }) {
  const client = useQueryClient();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [queuedClose, setQueuedClose] = useState<{ action: () => void } | null>(null);
  const closeAction = useRef<(() => void) | null>(null);
  const inFlight = useRef(false);
  const settingsLeave = useRef<SettingsLeaveGuard | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    // The daemon can already be running when another desktop window opens.
    if (isDesktop) void syncRequest('automatic').then(() => client.invalidateQueries()).catch(() => {});
    return () => { mounted.current = false; };
  }, [client]);
  async function synchronize() {
    if (inFlight.current) return;
    inFlight.current = true; setBusy(true); setError('');
    try {
      // Another background/manual exchange may own the lock; wait for its result
      // then exchange again so the latest flushed card is definitely included.
      for (let attempt = 0; ; attempt += 1) {
        try { await syncRequest('automatic'); break; }
        catch (cause) {
          if (normalizeError(cause).code !== 'BUSY' || attempt >= 120) throw cause;
          await new Promise(resolve => setTimeout(resolve, 500));
          if (!mounted.current) return;
        }
      }
      if (mounted.current) closeAction.current?.();
    } catch (cause) {
      if (mounted.current) setError(normalizeError(cause).message);
    } finally {
      inFlight.current = false;
      if (mounted.current) setBusy(false);
    }
  }
  function prepareClose(action: () => void) {
    if (closeAction.current) return;
    const proceed = () => requestLeave(() => {
      closeAction.current = action;
      setOpen(true); void synchronize();
    });
    if (settingsLeave.current) settingsLeave.current(proceed); else proceed();
  }
  useEffect(() => {
    if (queuedClose && !pendingWrites) {
      setQueuedClose(null); prepareClose(queuedClose.action);
    }
  }, [queuedClose, pendingWrites]);
  const closeError = useCardWindowClose(action => {
    if (pendingWrites) setQueuedClose({ action });
    else prepareClose(action);
  }, ready => {
    void setTrayExitReady(ready).catch(() => {});
  });
  function cancel() {
    if (inFlight.current) return;
    closeAction.current = null; setOpen(false); setError('');
  }
  return <NativeCloseManagedContext.Provider value={true}>
    <SettingsLeaveContext.Provider value={guard => { settingsLeave.current = guard; }}>{children}</SettingsLeaveContext.Provider>
    {closeError && <p role="alert" className={styles.error}>{closeError}</p>}
    <Dialog.Root open={open || Boolean(queuedClose)} onOpenChange={next => { if (!next && !queuedClose) cancel(); }}>
      <Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog}
        onEscapeKeyDown={event => { if (busy || queuedClose) event.preventDefault(); }}
        onPointerDownOutside={event => event.preventDefault()}>
        <Dialog.Title className={styles.dialogTitle}>Синхронизация перед выходом</Dialog.Title>
        <Dialog.Description className={styles.dialogDescription}>Закроем приложение после отправки сохранённых изменений на сервер.</Dialog.Description>
        {queuedClose ? <p role="status">Сохраняем изменения на устройстве…</p> : busy ? <p role="status">Отправляем изменения…</p> : error && <p role="alert" className={styles.error}>{error}</p>}
        {!busy && !queuedClose && <div className={styles.databaseActions}>
          <button type="button" className={styles.primary} onClick={() => void synchronize()}>Повторить отправку</button>
          <button type="button" className={styles.secondary} onClick={cancel}>Вернуться в приложение</button>
        </div>}
      </Dialog.Content></Dialog.Portal>
    </Dialog.Root>
  </NativeCloseManagedContext.Provider>;
}
