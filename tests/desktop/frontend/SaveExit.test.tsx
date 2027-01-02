import { createRef } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import { TaskCard, type TaskCardHandle } from '../../../apps/desktop/src/TaskCard';

const api = vi.hoisted(() => ({ getTask: vi.fn(), patchTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
let stored: TaskView;
beforeEach(() => {
  vi.resetAllMocks(); vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  stored = { task: { schema_version: 2, id: '43187c8d-e912-4e61-ac67-3fd247fc5dd7', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Сохранить задачу', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: '2026-12-09T12:00:00Z', updated_at: '2026-12-09T12:00:00Z', completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'initial', availability: 'available', committed: true, index_pending: false };
  api.getTask.mockImplementation(async () => structuredClone(stored));
  api.patchTask.mockImplementation(async (_view: TaskView, patch: object) => {
    stored = { ...stored, etag: `${stored.etag}-saved`, task: { ...stored.task, ...patch, revision: stored.task.revision + 1 } };
    return structuredClone(stored);
  });
});
function mount() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const onNavigate = vi.fn(), navigationRef = createRef<TaskCardHandle>();
  render(<QueryClientProvider client={client}><TaskCard view={stored} views={[stored]} canWrite hasMore={false} loadingMore={false} loadMore={() => {}} onNavigate={onNavigate} navigationRef={navigationRef} projectName="Проект" /></QueryClientProvider>);
  return { onNavigate, navigationRef };
}
function edit(value = 'Сохранённый текст') { fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value } }); }

describe('automatic save before leaving', () => {
  it('flushes immediately and leaves only after success, with no confirmation or save button', async () => {
    const ui = mount(); edit();
    let resolve!: (value: TaskView) => void;
    api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    fireEvent.click(screen.getByRole('button', { name: 'Назад к пространству' }));
    expect(ui.onNavigate).not.toHaveBeenCalled(); expect(screen.queryByRole('button', { name: 'Сохранить изменения' })).not.toBeInTheDocument();
    resolve({ ...stored, etag: 'saved', task: { ...stored.task, description: 'Сохранённый текст' } });
    await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledExactlyOnceWith(null));
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();
  });

  it('keeps the draft and error after failure and retries the same request on the next exit attempt', async () => {
    api.patchTask.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Сохранение не подтверждено', current: null, field_errors: {}, retryable: true, request_id: null });
    const ui = mount(); edit(); const destination = vi.fn();
    act(() => ui.navigationRef.current!.requestLeave(destination));
    await screen.findByText('Сохранение не подтверждено');
    expect(destination).not.toHaveBeenCalled(); expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Сохранённый текст');
    act(() => ui.navigationRef.current!.requestLeave(destination));
    await waitFor(() => expect(destination).toHaveBeenCalledOnce());
    expect(ui.onNavigate).not.toHaveBeenCalled(); expect(api.patchTask.mock.calls[0][2]).toBe(api.patchTask.mock.calls[1][2]);
  });

  it('waits for the pending write and flushes typing made during that write before leaving', async () => {
    const ui = mount(); edit('Первый текст');
    let resolve!: (value: TaskView) => void;
    api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Описание' }), { key: 'Enter', ctrlKey: true });
    edit('Более новый текст'); const destination = vi.fn(); act(() => ui.navigationRef.current!.requestLeave(destination));
    expect(api.patchTask).toHaveBeenCalledTimes(1); expect(destination).not.toHaveBeenCalled();
    resolve({ ...stored, etag: 'first-saved', task: { ...stored.task, description: 'Первый текст' } });
    await waitFor(() => expect(destination).toHaveBeenCalledOnce());
    expect(api.patchTask.mock.calls[1][0].etag).toBe('first-saved');
    expect(api.patchTask.mock.calls[1][1]).toEqual({ description: 'Более новый текст' });
  });

  it('keeps invalid title drafts in the card without writing or navigating', async () => {
    const ui = mount();
    fireEvent.change(screen.getByRole('textbox', { name: 'Название' }), { target: { value: '' } });
    act(() => ui.navigationRef.current!.requestLeave(vi.fn()));
    expect(screen.getByRole('alert')).toHaveTextContent('Укажите название');
    expect(api.patchTask).not.toHaveBeenCalled(); expect(ui.onNavigate).not.toHaveBeenCalled();
  });
});
