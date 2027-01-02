import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import { useCardAutosave } from '../../../apps/desktop/src/useCardAutosave';
import { useCardWindowClose } from '../../../apps/desktop/src/cardWindowClose';

const native = vi.hoisted(() => ({ isTauri: vi.fn(), onCloseRequested: vi.fn(), destroy: vi.fn(), stop: vi.fn() }));
const api = vi.hoisted(() => ({ patchTask: vi.fn() }));
vi.mock('@tauri-apps/api/core', async original => ({ ...await original<typeof import('@tauri-apps/api/core')>(), isTauri: native.isTauri }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => native }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
let close: (event: { preventDefault: () => void }) => void;
let view: TaskView;
beforeEach(() => {
  vi.resetAllMocks(); native.isTauri.mockReturnValue(true); native.destroy.mockResolvedValue(undefined);
  native.onCloseRequested.mockImplementation(async listener => { close = listener; return native.stop; });
  view = { task: { schema_version: 2, id: '43187c8d-e912-4e61-ac67-3fd247fc5dd7', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Закрытие', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: '2026-12-09T12:00:00Z', updated_at: '2026-12-09T12:00:00Z', completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'initial', availability: 'available', committed: true, index_pending: false };
  api.patchTask.mockImplementation(async (base: TaskView, patch: object) => ({ ...base, etag: 'saved', task: { ...base.task, ...patch, revision: base.task.revision + 1 } }));
});
afterEach(() => { vi.restoreAllMocks(); });
function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return renderHook(() => {
    const editor = useCardAutosave(view, undefined, true, false);
    const closeError = useCardWindowClose(editor.requestLeave);
    return { ...editor, closeError };
  }, { wrapper: ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider> });
}

describe('native card close guard', () => {
  it('prevents native close, waits for the write and latest typing, then destroys the window once', async () => {
    const { result } = mount(); await act(async () => {});
    let resolve!: (value: TaskView) => void; api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    act(() => result.current.change('description', 'Первый')); act(() => { void result.current.save(true); });
    act(() => result.current.change('description', 'Самый новый'));
    const preventDefault = vi.fn(); act(() => close({ preventDefault }));
    expect(preventDefault).toHaveBeenCalledOnce(); expect(native.destroy).not.toHaveBeenCalled(); expect(api.patchTask).toHaveBeenCalledTimes(1);
    await act(async () => resolve({ ...view, etag: 'first', task: { ...view.task, description: 'Первый', revision: 2 } }));
    await waitFor(() => expect(native.destroy).toHaveBeenCalledOnce());
    expect(api.patchTask.mock.calls[1][1]).toEqual({ description: 'Самый новый' });
  });

  it('keeps the window open on invalid drafts and failed writes', async () => {
    const { result } = mount(); await act(async () => {});
    act(() => result.current.change('title', '')); act(() => close({ preventDefault: vi.fn() }));
    expect(api.patchTask).not.toHaveBeenCalled(); expect(native.destroy).not.toHaveBeenCalled();
    act(() => result.current.change('title', 'Исправлено'));
    api.patchTask.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Запись недоступна', field_errors: {}, current: null, retryable: true, request_id: null });
    act(() => close({ preventDefault: vi.fn() })); await waitFor(() => expect(result.current.error?.message).toBe('Запись недоступна'));
    expect(native.destroy).not.toHaveBeenCalled();
  });

  it('does not call native APIs outside Tauri and releases a late listener after unmount', async () => {
    native.isTauri.mockReturnValue(false); const first = mount(); expect(native.onCloseRequested).not.toHaveBeenCalled(); first.unmount();
    native.isTauri.mockReturnValue(true); let resolve!: (stop: () => void) => void;
    native.onCloseRequested.mockReturnValueOnce(new Promise<() => void>(done => { resolve = done; }));
    const second = mount(); second.unmount(); await act(async () => resolve(native.stop)); expect(native.stop).toHaveBeenCalledOnce();
  });

  it('reports listener setup and native destroy errors', async () => {
    native.onCloseRequested.mockRejectedValueOnce(new Error('listener failure'));
    const first = mount(); await waitFor(() => expect(first.result.current.closeError).toContain('listener failure')); first.unmount();
    native.destroy.mockRejectedValueOnce(new Error('destroy failure')); const second = mount(); await act(async () => {});
    act(() => close({ preventDefault: vi.fn() })); await waitFor(() => expect(second.result.current.closeError).toContain('destroy failure'));
  });
});
