import { createContext, useContext, useEffect, useRef, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

/** An app-level guard includes cards and list screens without duplicate listeners. */
export const NativeCloseManagedContext = createContext(false);

/** A native close request must use the same flush guard as in-app navigation. */
export function useCardWindowClose(requestLeave: (action: () => void) => void) {
  const managed = useContext(NativeCloseManagedContext);
  const [error, setError] = useState('');
  const leave = useRef(requestLeave); leave.current = requestLeave;
  useEffect(() => {
    if (!isTauri() || managed) return;
    const window = getCurrentWindow();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void window.onCloseRequested(event => {
      event.preventDefault();
      leave.current(() => { void window.destroy().catch(reason => setError(`Не удалось закрыть окно: ${String(reason)}`)); });
    }).then(stop => { if (disposed) stop(); else unlisten = stop; }).catch(reason => { if (!disposed) setError(`Не удалось подключить сохранение при закрытии окна: ${String(reason)}`); });
    return () => { disposed = true; unlisten?.(); };
  }, [managed]);
  return error;
}
