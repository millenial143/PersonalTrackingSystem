import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { Tracker, createQueryClient } from '../../../apps/desktop/src/App';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import { completedNewestFirst, projectTaskPositions } from '../../../apps/desktop/src/TaskList';
import { readTaskPageSize, saveTaskPageSize, TaskDisplaySettings, TASK_PAGE_SIZE_KEY, TASK_PAGE_SIZES_KEY } from '../../../apps/desktop/src/TaskDisplaySettings';

const api = vi.hoisted(() => ({ bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), getTask: vi.fn(), reorderTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));
const id = '79b85c73-2137-4550-9da2-e1b3e87d56fc';
const stamp = '2026-12-09T10:00:00Z';
const project = { project_id: id, name: 'Личное', canonical_path: '', availability: 'available', etag: 'project', diagnostics: [], project: { schema_version: 1, id, name: 'Личное', description: '', created_at: stamp, updated_at: stamp, archived_at: null, revision: 1 } };
function task(title: string, completed?: string, parent?: TaskView): TaskView {
  const result = { task: { schema_version: 2, id: crypto.randomUUID(), project_id: id, parent_task_id: parent?.task.id ?? null, title, description: '', outcome: '', status: completed ? 'done' as const : 'todo' as const, priority: 'none' as const, planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: completed ?? null, deleted_at: null, revision: 1, extensions: {} }, etag: title, availability: 'available' as const, committed: true, index_pending: false };
  return result;
}
function page(tasks: TaskView[], next: string | null = null) { return { tasks: structuredClone(tasks), diagnostics: [], next_cursor: next, order_etag: 'order' }; }
function mount() { render(<QueryClientProvider client={createQueryClient()}><Tracker /></QueryClientProvider>); }
async function openProject() { mount(); await userEvent.click(await screen.findByRole('button', { name: 'Личное' })); }
beforeEach(() => {
  vi.resetAllMocks();
  const stored = new Map<string, string>();
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); }, removeItem: (key: string) => { stored.delete(key); }, clear: () => stored.clear() });
  saveTaskPageSize(2);
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  api.bootstrap.mockResolvedValue({ projects: [project], personal_project_id: id });
  api.getDashboard.mockResolvedValue({ sections: [], total: 0, partial: false, diagnostics: [], next_cursor: null });
  api.listTasks.mockResolvedValue(page([]));
});
afterEach(() => { vi.unstubAllGlobals(); });

describe('Task display limits', () => {
  it('keeps a complete device draft through external storage changes and a failed save', async () => {
    const user = userEvent.setup();
    const dirty = vi.fn();
    const labels = ['Открытые задачи', 'Неактивные задачи', 'Идеи', 'Завершённые задачи', 'Задачи в обзоре'];
    const field = (label: string) => screen.getByRole('spinbutton', { name: label });
    render(<TaskDisplaySettings onDirtyChange={dirty} />);
    function external(count: number) {
      act(() => {
        window.localStorage.setItem(TASK_PAGE_SIZES_KEY, JSON.stringify({ active: count, inactive: count, idea: count, completed: count, dashboard: count }));
        window.dispatchEvent(new StorageEvent('storage', { key: TASK_PAGE_SIZES_KEY }));
      });
    }
    external(6);
    for (const label of labels) expect(field(label)).toHaveValue(6);
    for (const [index, label] of labels.entries()) fireEvent.change(field(label), { target: { value: String(index + 11) } });
    external(25);
    for (const [index, label] of labels.entries()) expect(field(label)).toHaveValue(index + 11);
    expect(dirty).toHaveBeenLastCalledWith(true);
    expect(screen.getByText(/изменилось в другом окне/)).toBeVisible();
    const storage = vi.spyOn(window.localStorage, 'setItem').mockImplementation(() => { throw new Error('unavailable'); });
    await user.click(screen.getByRole('button', { name: 'Сохранить мои значения' }));
    expect(screen.getByRole('alert')).toHaveTextContent('Не удалось сохранить');
    expect(dirty).toHaveBeenLastCalledWith(true);
    expect(readTaskPageSize()).toBe(25);
    storage.mockRestore();
    await user.click(screen.getByRole('button', { name: 'Сохранить мои значения' }));
    expect(dirty).toHaveBeenLastCalledWith(false);
    expect(readTaskPageSize()).toBe(11);
    expect(readTaskPageSize('dashboard')).toBe(15);
    fireEvent.change(field(labels[0]), { target: { value: '77' } });
    external(30);
    await user.click(screen.getByRole('button', { name: 'Загрузить сохранённые значения' }));
    for (const label of labels) expect(field(label)).toHaveValue(30);
    expect(dirty).toHaveBeenLastCalledWith(false);
  });

  it('persists a validated device preference and reports storage failure', async () => {
    window.localStorage.removeItem(TASK_PAGE_SIZES_KEY); window.localStorage.removeItem(TASK_PAGE_SIZE_KEY); expect(readTaskPageSize()).toBe(20);
    window.localStorage.setItem(TASK_PAGE_SIZE_KEY, '0'); expect(readTaskPageSize()).toBe(20);
    window.localStorage.setItem(TASK_PAGE_SIZE_KEY, '2.5'); expect(readTaskPageSize()).toBe(20);
    window.localStorage.removeItem(TASK_PAGE_SIZE_KEY);
    const user = userEvent.setup(); const view = render(<TaskDisplaySettings />);
    const input = screen.getByRole('spinbutton', { name: 'Открытые задачи' });
    await user.clear(input); await user.type(input, '3'); await user.click(screen.getByRole('button', { name: 'Сохранить количество' }));
    expect(readTaskPageSize()).toBe(3); view.unmount(); render(<TaskDisplaySettings />);
    expect(screen.getByRole('spinbutton', { name: 'Открытые задачи' })).toHaveValue(3);
    expect(() => saveTaskPageSize(0)).toThrow(); expect(() => saveTaskPageSize(501)).toThrow();
    const storage = vi.spyOn(window.localStorage, 'setItem').mockImplementation(() => { throw new Error('unavailable'); });
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Открытые задачи' }), { target: { value: '4' } });
    fireEvent.submit(screen.getByRole('spinbutton', { name: 'Открытые задачи' }).closest('form')!);
    expect(await screen.findByRole('alert')).toHaveTextContent('Не удалось сохранить');
    expect(readTaskPageSize()).toBe(3); storage.mockRestore();
  });

  it('shows N roots, fills child-only pages, and reveals the next N on request', async () => {
    const root = task('Первый'), child = task('Подзадача', undefined, root), second = task('Второй'), third = task('Третий'), fourth = task('Четвёртый'), fifth = task('Пятый');
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => cursor === 'third' ? page([fourth, fifth]) : cursor ? page([root, second, third], 'third') : page([child], 'second'));
    await openProject();
    const list = await screen.findByRole('list', { name: 'Открытые задачи' });
    await waitFor(() => expect(within(list).getAllByRole('listitem')).toHaveLength(2));
    expect(screen.queryByRole('button', { name: 'Подзадача' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Третий' })).not.toBeInTheDocument();
    expect(api.listTasks.mock.calls.map(call => call[1])).toEqual([undefined, 'second']);
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить следующие открытые задачи' }));
    await screen.findByRole('button', { name: 'Четвёртый' });
    expect(within(list).getAllByRole('listitem')).toHaveLength(4);
    expect(screen.queryByRole('button', { name: 'Пятый' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить следующие открытые задачи' }));
    expect(await screen.findByRole('button', { name: 'Пятый' })).toBeVisible();
    expect(screen.getByLabelText('Номер задачи: 5')).toBeVisible();
  });

  it('sorts completed tasks across every backend page before showing the first N', async () => {
    const roots = [task('Открытая1'), task('Открытая2'), task('Открытая3')];
    const old = task('Старая', '2026-12-01T10:00:00Z'), middle = task('Средняя', '2026-12-02T10:00:00Z'), recent = task('Свежая', '2026-12-03T10:00:00Z');
    let finish: (value: ReturnType<typeof page>) => void = () => {};
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => cursor ? new Promise(resolve => { finish = resolve; }) : page([...roots, old], 'later'));
    await openProject(); await screen.findByRole('button', { name: 'Открытая1' });
    expect(api.listTasks).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    await screen.findByText('Загружаем завершённые задачи…');
    expect(screen.queryByRole('list', { name: 'Завершённые задачи' })).not.toBeInTheDocument();
    await act(async () => { finish(page([middle, recent])); });
    const list = await screen.findByRole('list', { name: 'Завершённые задачи' });
    expect(within(list).getAllByRole('listitem').map(row => row.getAttribute('data-task-id'))).toEqual([recent.task.id, middle.task.id]);
    expect(within(list).getByLabelText('Номер задачи: 4')).toBeVisible();
    const completedTitle = screen.getByRole('button', { name: 'Свежая' });
    expect(completedTitle).not.toHaveAttribute('aria-keyshortcuts');
    fireEvent.keyDown(completedTitle, { altKey: true, key: 'ArrowUp' });
    expect(api.reorderTask).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить следующие завершённые задачи' }));
    expect(within(list).getAllByRole('listitem')).toHaveLength(3);
    expect(projectTaskPositions([...roots, old, middle, recent]).get(recent.task.id)).toBe(4);
    const canceled = task('Отменённая'); canceled.task.status = 'canceled'; canceled.task.updated_at = '2026-12-04T10:00:00Z';
    expect(completedNewestFirst([old, canceled, recent])[0]).toBe(canceled);
  });

  it('retains the limit after refresh and resets it when the device setting changes', async () => {
    const roots = [task('Первый'), task('Второй'), task('Третий')]; api.listTasks.mockResolvedValue(page(roots));
    await openProject(); await screen.findByRole('button', { name: 'Первый' });
    expect(screen.queryByRole('button', { name: 'Третий' })).not.toBeInTheDocument();
    await act(async () => { saveTaskPageSize(1); });
    expect(screen.queryByRole('button', { name: 'Второй' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить следующие открытые задачи' }));
    expect(await screen.findByRole('button', { name: 'Второй' })).toBeVisible();
    await userEvent.click(screen.getByTitle('Обновить задачи'));
    expect(await screen.findByRole('button', { name: 'Второй' })).toBeVisible();
  });

  it('uses the setting as dashboard page size', async () => {
    mount(); await waitFor(() => expect(api.getDashboard).toHaveBeenCalledWith(expect.objectContaining({ limit: 2 })));
    await act(async () => { saveTaskPageSize(4); });
    await waitFor(() => expect(api.getDashboard).toHaveBeenCalledWith(expect.objectContaining({ limit: 4 })));
  });

  it('stops automatic retries when the same cursor repeatedly expires', async () => {
    const child = task('Недоступная подзадача', undefined, task('Родитель'));
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => {
      if (cursor) throw { code: 'CURSOR_EXPIRED', message: 'Повторный устаревший курсор', retryable: true, field_errors: {}, request_id: null, current: null };
      return page([child], 'same');
    });
    await openProject(); await screen.findByText('Повторный устаревший курсор');
    await waitFor(() => expect(api.listTasks).toHaveBeenCalledTimes(4));
    expect(screen.queryByRole('button', { name: 'Недоступная подзадача' })).not.toBeInTheDocument();
  });
});
