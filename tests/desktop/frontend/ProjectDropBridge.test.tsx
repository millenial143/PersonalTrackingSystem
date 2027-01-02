import { beforeEach, expect, it, vi } from 'vitest';
import { waitFor } from '@testing-library/react';
import { adoptDatabaseContext, listenProjectDrop, openProjectFolder } from '../../../apps/desktop/src/bridge';
const native = vi.hoisted(() => ({ listen: vi.fn(), stop: vi.fn(), invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: native.invoke, isTauri: () => true }));
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: () => ({ onDragDropEvent: native.listen }) }));
let receive: (event: { payload: unknown }) => void;
beforeEach(() => {
  vi.resetAllMocks();
  adoptDatabaseContext(undefined);
  native.listen.mockImplementation(async handler => { receive = handler; return native.stop; });
});
it('keeps GTK logical coordinates at GDK scale 2 and drops queued events after unsubscribe', async () => {
  Object.defineProperty(window, 'devicePixelRatio', { configurable: true, value: 2 });
  const callback = vi.fn(), error = vi.fn();
  const stop = await listenProjectDrop(callback, error);
  receive({ payload: { type: 'drop', position: { x: 110, y: 120 }, paths: ['/tmp/Папка'] } });
  await waitFor(() => expect(callback).toHaveBeenCalledWith({ type: 'drop', x: 110, y: 120, paths: ['/tmp/Папка'] }));
  receive({ payload: { type: 'drop', position: { x: 50, y: 60 }, paths: ['/tmp/ignored'] } });
  stop();
  await Promise.resolve();
  expect(callback).toHaveBeenCalledTimes(1); expect(native.stop).toHaveBeenCalledOnce(); expect(error).not.toHaveBeenCalled();
});
it('opens a project by ID in the loaded database rather than accepting a frontend path', async () => {
  adoptDatabaseContext('loaded-database');
  await openProjectFolder('project-id');
  expect(native.invoke).toHaveBeenCalledWith('open_project_folder', { projectId: 'project-id', expectedDatabase: 'loaded-database' });
});
