import { createRef } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ApiError, TaskView } from '../../../apps/desktop/src/bridge';
import type { TaskPatch } from '../../../apps/desktop/src/contracts';
import { TaskCard, type TaskCardHandle } from '../../../apps/desktop/src/TaskCard';
import { TaskList } from '../../../apps/desktop/src/TaskList';
import { TaskDragProvider } from '../../../apps/desktop/src/TaskDrag';

const api = vi.hoisted(() => ({ getTask: vi.fn(), patchTask: vi.fn(), deleteTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const stamp = '2026-12-09T12:00:00Z';
let stored: TaskView;
function fixture(): TaskView {
  return { task: { schema_version: 2, id: '8066db64-dfb4-40e1-9af0-1436aa7518fb', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Проверить итог', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'initial', availability: 'available', committed: true, index_pending: false };
}
function failure(code: ApiError['code'], message: string, current: unknown = null): ApiError {
  return { code, message, current, field_errors: {}, retryable: true, request_id: null };
}
function mountCard(canWrite = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const navigationRef = createRef<TaskCardHandle>(); const onNavigate = vi.fn();
  const ui = render(<QueryClientProvider client={client}><TaskCard view={structuredClone(stored)} views={[structuredClone(stored)]} canWrite={canWrite} hasMore={false} loadingMore={false} loadMore={() => {}} onNavigate={onNavigate} navigationRef={navigationRef} projectName="Проект" /></QueryClientProvider>);
  return { ...ui, client, onNavigate, navigationRef };
}
const complete = () => screen.getByRole('button', { name: 'Завершить задачу' });
const outcome = () => screen.getByRole('textbox', { name: 'Итог' });
beforeEach(() => {
  vi.resetAllMocks(); vi.spyOn(window, 'scrollTo').mockImplementation(() => {}); stored = fixture();
  api.getTask.mockImplementation(async () => structuredClone(stored));
  api.patchTask.mockImplementation(async (view: TaskView, patch: TaskPatch) => {
    stored = { ...view, etag: `${view.etag}-saved`, task: { ...view.task, ...patch, revision: view.task.revision + 1 } } as TaskView;
    return structuredClone(stored);
  });
  api.deleteTask.mockImplementation(async (view: TaskView) => {
    stored = { ...view, etag: `${view.etag}-deleted`, task: { ...view.task, deleted_at: stamp, revision: view.task.revision + 1 } };
    return structuredClone(stored);
  });
});

describe('task outcome and card actions', () => {
  it('requires a nonblank outcome, saves the complete draft in one mutation and only then leaves', async () => {
    const user = userEvent.setup(); const ui = mountCard();
    expect(complete()).toBeDisabled(); fireEvent.change(outcome(), { target: { value: ' \n ' } }); expect(complete()).toBeDisabled();
    fireEvent.change(outcome(), { target: { value: 'Проверено тестами' } });
    fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value: 'Обновлённое описание' } });
    let resolve!: (value: TaskView) => void; api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    await user.click(complete());
    expect(api.patchTask).toHaveBeenCalledWith(expect.objectContaining({ etag: 'initial' }), { outcome: 'Проверено тестами', description: 'Обновлённое описание', status: 'done' }, expect.any(String));
    expect(ui.onNavigate).not.toHaveBeenCalled();
    resolve({ ...stored, etag: 'completed', task: { ...stored.task, outcome: 'Проверено тестами', description: 'Обновлённое описание', status: 'done', completed_at: stamp } });
    await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
  });

  it('reopens historical completed tasks without requiring or inventing an outcome', async () => {
    stored.task.status = 'done'; stored.task.completed_at = stamp;
    const user = userEvent.setup(); const ui = mountCard();
    expect(outcome()).toHaveValue('');
    await user.click(screen.getByRole('button', { name: 'Открыть задачу' }));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledWith(expect.anything(), { status: 'todo' }, expect.any(String)));
    expect(ui.onNavigate).not.toHaveBeenCalled(); expect(await screen.findByRole('button', { name: 'Завершить задачу' })).toBeDisabled();
  });

  it('keeps outcome drafts on conflict and transfers only their changed fields to the fresh version', async () => {
    const fresh = { ...stored, etag: 'fresh', task: { ...stored.task, description: 'Чужое описание', outcome: 'Чужой итог' } };
    api.getTask.mockResolvedValueOnce(structuredClone(stored)).mockResolvedValue(fresh);
    api.patchTask.mockRejectedValueOnce(failure('CONFLICT', 'Версия изменилась', fresh));
    const user = userEvent.setup(); const ui = mountCard();
    fireEvent.change(outcome(), { target: { value: 'Мой итог' } }); await user.click(complete());
    await screen.findByText('Ваша версия отличается от обновлённой. Какую сохранить?'); expect(outcome()).toHaveValue('Мой итог'); expect(ui.onNavigate).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Сохранить мои правки' }));
    expect(outcome()).toHaveValue('Мой итог'); expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Чужое описание');
    await waitFor(() => expect(api.patchTask.mock.calls[1]).toEqual([expect.objectContaining({ etag: 'fresh' }), { outcome: 'Мой итог', status: 'done' }, expect.any(String)]));
  });

  it('retains the request ID after a lost completion response', async () => {
    api.patchTask.mockRejectedValueOnce(failure('IO_ERROR', 'Ответ потерян'));
    const user = userEvent.setup(); const ui = mountCard(); fireEvent.change(outcome(), { target: { value: 'Готово' } });
    await user.click(complete()); await screen.findByText('Ответ потерян'); expect(ui.onNavigate).not.toHaveBeenCalled();
    await user.click(complete()); await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
    expect(api.patchTask.mock.calls[1][2]).toBe(api.patchTask.mock.calls[0][2]);
  });

  it('flushes outcome drafts on navigation and enforces the UTF-8 length limit', async () => {
    const user = userEvent.setup(); const ui = mountCard(); fireEvent.change(outcome(), { target: { value: 'Не потерять' } });
    await user.click(screen.getByRole('button', { name: 'Назад к пространству' })); await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
    expect(api.patchTask.mock.calls[0][1]).toEqual({ outcome: 'Не потерять' });
    fireEvent.change(outcome(), { target: { value: 'я'.repeat(32769) } });
    expect(complete()).toBeDisabled(); expect(screen.getByRole('alert')).toHaveTextContent('до 64 КиБ');
  });

  it('confirms card deletion, preserves drafts on cancel, and leaves after confirmed success', async () => {
    const user = userEvent.setup(); const ui = mountCard(); fireEvent.change(outcome(), { target: { value: 'Черновик' } });
    await user.click(screen.getByRole('button', { name: 'Удалить задачу' })); let dialog = screen.getByRole('alertdialog');
    expect(dialog).toHaveTextContent('Несохранённые изменения'); expect(api.deleteTask).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole('button', { name: 'Отмена' })); expect(outcome()).toHaveValue('Черновик');
    await user.click(screen.getByRole('button', { name: 'Удалить задачу' })); dialog = screen.getByRole('alertdialog');
    await user.click(within(dialog).getByRole('button', { name: 'Удалить задачу' }));
    await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
    expect(api.deleteTask).toHaveBeenCalledWith(expect.objectContaining({ etag: 'initial' }), expect.any(String));
    expect(api.patchTask).not.toHaveBeenCalled();
  });

  it('does not automatically retry destructive conflicts; refresh requires a second confirmation', async () => {
    const user = userEvent.setup(); mountCard(); api.deleteTask.mockRejectedValueOnce(failure('CONFLICT', 'Новая версия'));
    await user.click(screen.getByRole('button', { name: 'Удалить задачу' })); const dialog = screen.getByRole('alertdialog');
    await user.click(within(dialog).getByRole('button', { name: 'Удалить задачу' })); await screen.findByText('Новая версия');
    const oldRequest = api.deleteTask.mock.calls[0][1];
    expect(within(dialog).getByRole('button', { name: 'Удалить задачу' })).toBeDisabled();
    stored = { ...stored, etag: 'new-version', task: { ...stored.task, title: 'Новое название' } };
    await user.click(within(dialog).getByRole('button', { name: 'Обновить версию задачи' }));
    await waitFor(() => expect(dialog).toHaveTextContent('Новое название')); expect(api.deleteTask).toHaveBeenCalledTimes(1);
    await user.click(within(dialog).getByRole('button', { name: 'Удалить задачу' }));
    await waitFor(() => expect(api.deleteTask).toHaveBeenCalledTimes(2)); expect(api.deleteTask.mock.calls[1][0].etag).toBe('new-version'); expect(api.deleteTask.mock.calls[1][1]).not.toBe(oldRequest);
  });

  it('keeps write actions disabled on read-only cards', () => {
    stored.task.outcome = 'Готово'; mountCard(false);
    expect(outcome()).toBeDisabled(); expect(complete()).toBeDisabled(); expect(screen.getByRole('button', { name: 'Удалить задачу' })).toBeDisabled();
  });
});

describe('project row deletion', () => {
  it('confirms without opening or reordering the row, preserves request ID on a retry', async () => {
    const user = userEvent.setup(); const client = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
    const onOpen = vi.fn(), onMove = vi.fn(), onBusyChange = vi.fn();
    render(<QueryClientProvider client={client}><TaskDragProvider disabled={false} onDrop={() => {}}><TaskList views={[stored]} startNumber={1} label="Задачи" disabled={false} openingDisabled={false} orderEtag="order" onOpen={onOpen} onMove={onMove} onBusyChange={onBusyChange} /></TaskDragProvider></QueryClientProvider>);
    api.deleteTask.mockRejectedValueOnce(failure('IO_ERROR', 'Нет ответа на удаление'));
    await user.click(screen.getByRole('button', { name: 'Удалить задачу: Проверить итог' }));
    expect(onOpen).not.toHaveBeenCalled(); expect(onMove).not.toHaveBeenCalled(); expect(api.deleteTask).not.toHaveBeenCalled();
    const dialog = screen.getByRole('alertdialog'); await user.click(within(dialog).getByRole('button', { name: 'Удалить задачу' }));
    await screen.findByText('Нет ответа на удаление');
    let resolve!: (value: TaskView) => void; api.deleteTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    await user.click(within(dialog).getByRole('button', { name: 'Удалить задачу' }));
    await waitFor(() => expect(onBusyChange).toHaveBeenCalledWith(true));
    resolve({ ...stored, task: { ...stored.task, deleted_at: stamp } });
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(api.deleteTask.mock.calls[1][1]).toBe(api.deleteTask.mock.calls[0][1]); expect(onBusyChange).toHaveBeenCalledWith(true);
  });
});
