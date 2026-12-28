import { useSyncExternalStore } from 'react';

const key = 'pts.window-close';
const changed = new window.EventTarget();

export type WindowClosePreference = 'ask' | 'tray' | 'quit';

export function readWindowClosePreference(): WindowClosePreference {
  const value = window.localStorage?.getItem(key);
  return value === 'tray' || value === 'quit' ? value : 'ask';
}

export function saveWindowClosePreference(value: WindowClosePreference) {
  window.localStorage?.setItem(key, value);
  changed.dispatchEvent(new window.Event('change'));
}

function subscribe(listener: () => void) {
  changed.addEventListener('change', listener);
  window.addEventListener('storage', listener);
  return () => {
    changed.removeEventListener('change', listener);
    window.removeEventListener('storage', listener);
  };
}

export function useWindowClosePreference() {
  return useSyncExternalStore(subscribe, readWindowClosePreference);
}
