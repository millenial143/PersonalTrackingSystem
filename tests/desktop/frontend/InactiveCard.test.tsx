import { createRef } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ApiError, TaskView } from '../../../apps/desktop/src/bridge';
import { TaskCard, type TaskCardHandle } from '../../../apps/desktop/src/TaskCard';
import { isIdea, isInactive, taskActivity, taskCategory } from '../../../apps/desktop/src/taskActivity';

const api = vi.hoisted(() => ({ getTask: vi.fn(), patchTask: vi.fn(), createTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
let stored: TaskView;
beforeEach(() => {
  vi.resetAllMocks(); vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  const task = { schema_version: 2, id: '43187c8d-e912-4e61-ac67-3fd247fc5dd7', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Отложенная работа', description: '', outcome: '', status: 'doing' as const, priority: 'none' as const, planned_on: '2026-12-10', due: null, tags: [], checklist: [], file_links: [], source: null, created_at: '2026-12-09T12:00:00Z', updated_at: '2026-12-09T12:00:00Z', completed_at: null, deleted_at: null, revision: 1, extensions: { custom: { keep: true } } };
  stored = { task, etag: 'initial', availability: 'available', committed: true, index_pending: false };
  api.getTask.mockImplementation(async () => structuredClone(stored));
  api.patchTask.mockImplementation(async (snapshot: TaskView, patch: object) => {
    stored = { ...snapshot, etag: `${snapshot.etag}-saved`, task: { ...snapshot.task, ...patch, revision: snapshot.task.revision + 1 } };
    return structuredClone(stored);
  });
  api.createTask.mockResolvedValue(stored);
});
function mount(views = [stored], canWrite = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const onNavigate = vi.fn(), navigationRef = createRef<TaskCardHandle>();
  render(<QueryClientProvider client={client}><TaskCard view={stored} views={views} canWrite={canWrite} hasMore={false} loadingMore={false} loadMore={() => {}} onNavigate={onNavigate} navigationRef={navigationRef} projectName="Проект" /></QueryClientProvider>);
  return { onNavigate, navigationRef, client };
}
const category = () => screen.getByRole('button', { name: 'Категория задачи' });
async function chooseCategory(user: ReturnType<typeof userEvent.setup>, label: string) {
  await user.click(category());
  await user.click(screen.getByRole('option', { name: label }));
}
const save = () => fireEvent.keyDown(screen.getByRole('textbox', { name: 'Описание' }), { key: 'Enter', ctrlKey: true });

describe('inactive task card', () => {
  it('saves both flags together, preserving status, dates and unrelated extensions', async () => {
    const user = userEvent.setup(); const ui = mount();
    await chooseCategory(user, 'Неактивная'); await user.click(screen.getByRole('checkbox', { name: 'Задача для пользователя' }));
    save();
    await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
    expect(api.patchTask.mock.calls[0][1]).toEqual({ extensions: { custom: { keep: true }, 'pts.requires_user': true, 'pts.inactive': true, 'pts.idea': false } });
    expect(stored.task.status).toBe('doing'); expect(stored.task.planned_on).toBe('2026-12-10');
  });

  it('keeps the flag draft on failure, guards navigation and reuses the retry request', async () => {
    api.patchTask.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Запись недоступна', field_errors: {}, current: null, request_id: null, retryable: true } satisfies ApiError);
    const user = userEvent.setup(); const ui = mount();
    await chooseCategory(user, 'Неактивная'); save();
    await screen.findByText('Запись недоступна');
    expect(category()).toHaveTextContent('Неактивная'); expect(ui.onNavigate).not.toHaveBeenCalled();
    const destination = vi.fn(); act(() => ui.navigationRef.current!.requestLeave(destination));
    await waitFor(() => expect(destination).toHaveBeenCalledOnce());
    expect(api.patchTask.mock.calls[0][2]).toBe(api.patchTask.mock.calls[1][2]);
  });

  it('rebases only locally changed flags and preserves concurrent extensions', async () => {
    const newer: TaskView = { ...stored, etag: 'concurrent', task: { ...stored.task, extensions: { custom: 'new', 'pts.requires_user': true, other: 42 }, revision: 2 } };
    api.getTask.mockResolvedValueOnce(structuredClone(stored)).mockResolvedValue(newer);
    api.patchTask.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Конфликт', field_errors: {}, current: newer, request_id: null, retryable: false } satisfies ApiError);
    const user = userEvent.setup(); const ui = mount();
    await chooseCategory(user, 'Неактивная'); save();
    await user.click(await screen.findByRole('button', { name: 'Сохранить мои правки' }));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    expect(category()).toHaveTextContent('Неактивная'); expect(screen.getByRole('checkbox', { name: 'Задача для пользователя' })).toBeChecked(); expect(ui.onNavigate).not.toHaveBeenCalled();
    expect(api.patchTask.mock.calls[1][0].etag).toBe('concurrent');
    expect(api.patchTask.mock.calls[1][1]).toEqual({ extensions: { custom: 'new', 'pts.requires_user': true, other: 42, 'pts.inactive': true, 'pts.idea': false } });
    expect(api.patchTask.mock.calls[1][2]).not.toBe(api.patchTask.mock.calls[0][2]);
  });

  it('loads the current inactive flag when discarding a conflicting draft', async () => {
    stored.task.extensions['pts.inactive'] = true;
    const newer: TaskView = { ...stored, etag: 'concurrent', task: { ...stored.task, extensions: { ...stored.task.extensions }, revision: 2 } };
    api.getTask.mockResolvedValueOnce(structuredClone(stored)).mockResolvedValue(newer);
    api.patchTask.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Конфликт', field_errors: {}, current: newer, request_id: null, retryable: false } satisfies ApiError);
    const user = userEvent.setup(); mount();
    expect(category()).toHaveTextContent('Неактивная'); await chooseCategory(user, 'Активная'); save();
    await user.click(await screen.findByRole('button', { name: 'Принять обновлённую' }));
    expect(category()).toHaveTextContent('Неактивная'); expect(api.patchTask).toHaveBeenCalledTimes(1);
  });

  it('refreshes an untouched flag and disables it in a read-only card', async () => {
    const ui = mount([stored], false);
    expect(category()).toHaveTextContent('Активная'); expect(category()).toBeDisabled();
    await waitFor(() => expect(ui.client.getQueryData<TaskView>(['task', stored.task.project_id, stored.task.id])?.etag).toBe('initial'));
    stored = { ...stored, etag: 'external', task: { ...stored.task, extensions: { ...stored.task.extensions, 'pts.inactive': true } } };
    await act(async () => { await ui.client.invalidateQueries({ queryKey: ['task'] }); });
    await waitFor(() => expect(category()).toHaveTextContent('Неактивная'));
  });

  it('shows inactive children without overriding completed status or inheriting the parent flag', async () => {
    stored.task.extensions['pts.inactive'] = true;
    const child: TaskView = { ...stored, task: { ...stored.task, id: 'child', title: 'Подзадача', parent_task_id: stored.task.id } };
    const done: TaskView = { ...child, task: { ...child.task, id: 'done', title: 'Готовая подзадача', status: 'done' } };
    mount([stored, child, done]);
    expect(within(screen.getByRole('button', { name: 'Подзадача' }).closest('li')!).getByText('Неактивная')).toBeInTheDocument();
    expect(within(screen.getByRole('button', { name: 'Готовая подзадача' }).closest('li')!).getByText('Завершена')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Добавить подзадачу' }));
    await waitFor(() => expect(api.createTask).toHaveBeenCalledWith(stored.task.project_id, 'Задача 1', expect.any(String), { parent_task_id: stored.task.id }));
    expect(taskCategory(done.task)).toBe('completed');
    expect(taskCategory(child.task)).toBe('inactive');
    expect(isInactive({ ...child.task, extensions: { 'pts.inactive': 'true' } })).toBe(false);
  });

  it('switches every activity exclusively, retaining legacy flags and unrelated data', async () => {
    stored.task.extensions = { custom: 'keep', 'ltt.inactive': true };
    const user = userEvent.setup(); const ui = mount();
    expect(category()).toHaveTextContent('Неактивная');
    await chooseCategory(user, 'Идея'); save();
    await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
    expect(api.patchTask.mock.calls[0][1]).toEqual({ extensions: { custom: 'keep', 'ltt.inactive': false, 'pts.inactive': false, 'pts.idea': true } });
    expect(taskActivity(stored.task)).toBe('idea');
    expect(stored.task.status).toBe('doing'); expect(stored.task.planned_on).toBe('2026-12-10');
    await chooseCategory(user, 'Неактивная'); save();
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    expect(stored.task.extensions).toEqual({ custom: 'keep', 'ltt.inactive': true, 'pts.inactive': true, 'pts.idea': false });
    await chooseCategory(user, 'Активная'); save();
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(3));
    expect(stored.task.extensions).toEqual({ custom: 'keep', 'ltt.inactive': false, 'pts.inactive': false, 'pts.idea': false });
    expect(isIdea({ extensions: { 'pts.idea': 'true' } })).toBe(false);
  });

  it('rebases an idea draft onto a concurrent inactive task as one exclusive category', async () => {
    const newer: TaskView = { ...stored, etag: 'concurrent', task: { ...stored.task, extensions: { custom: 'new', 'pts.inactive': true, 'ltt.inactive': true, other: 42 }, revision: 2 } };
    api.getTask.mockResolvedValueOnce(structuredClone(stored)).mockResolvedValue(newer);
    api.patchTask.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Конфликт', field_errors: {}, current: newer, request_id: null, retryable: false } satisfies ApiError);
    const user = userEvent.setup(); mount();
    await chooseCategory(user, 'Идея'); save();
    expect(await screen.findByRole('table', { name: 'Различия версий' })).toHaveTextContent('КатегорияИдеяНеактивная');
    await user.click(screen.getByRole('button', { name: 'Сохранить мои правки' }));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(category()).toHaveTextContent('Идея'));
    expect(api.patchTask.mock.calls[1][1]).toEqual({ extensions: { custom: 'new', 'pts.inactive': false, 'ltt.inactive': false, other: 42, 'pts.idea': true } });
  });

  it('preserves a concurrent idea when the category was not edited locally', async () => {
    const newer: TaskView = { ...stored, etag: 'concurrent', task: { ...stored.task, extensions: { custom: 'new', 'pts.idea': true }, revision: 2 } };
    api.getTask.mockResolvedValueOnce(structuredClone(stored)).mockResolvedValue(newer);
    api.patchTask.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Конфликт', field_errors: {}, current: newer, request_id: null, retryable: false } satisfies ApiError);
    const user = userEvent.setup(); mount();
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'My draft'); save();
    await user.click(await screen.findByRole('button', { name: 'Сохранить мои правки' }));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(category()).toHaveTextContent('Идея'));
    expect(api.patchTask.mock.calls[1][1]).toEqual({ description: 'My draft' });
  });

  it('labels idea children but keeps completed ideas in their completed status', () => {
    const child: TaskView = { ...stored, task: { ...stored.task, id: 'idea-child', title: 'Идея ребёнок', parent_task_id: stored.task.id, extensions: { 'pts.idea': true } } };
    const done: TaskView = { ...child, task: { ...child.task, id: 'done-idea', title: 'Готовая идея', status: 'done' } };
    mount([stored, child, done]);
    expect(within(screen.getByRole('button', { name: 'Идея ребёнок' }).closest('li')!).getByText('Идея')).toBeVisible();
    expect(within(screen.getByRole('button', { name: 'Готовая идея' }).closest('li')!).getByText('Завершена')).toBeVisible();
    expect(taskCategory(done.task)).toBe('completed');
  });

});
