import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { Tracker, createQueryClient } from '../../../apps/desktop/src/App';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import { projectTaskPositions } from '../../../apps/desktop/src/TaskList';
import { readTaskPageSize, saveTaskPageSize, saveTaskPageSizes, TaskDisplaySettings, TASK_PAGE_SIZE_KEY, TASK_PAGE_SIZES_KEY } from '../../../apps/desktop/src/TaskDisplaySettings';

const api = vi.hoisted(() => ({ bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), getTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));
const id = '79b85c73-2137-4550-9da2-e1b3e87d56fc';
const stamp = '2026-12-09T10:00:00Z';
const project = { project_id: id, name: 'Личное', canonical_path: '', availability: 'available', etag: 'project', diagnostics: [], project: { schema_version: 1, id, name: 'Личное', description: '', created_at: stamp, updated_at: stamp, archived_at: null, revision: 1 } };
function task(title: string, inactive = false, done = false): TaskView {
  const result = { task: { schema_version: 2, id: crypto.randomUUID(), project_id: id, parent_task_id: null, title, description: '', outcome: '', status: done ? 'done' as const : 'todo' as const, priority: 'none' as const, planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: done ? stamp : null, deleted_at: null, revision: 1, extensions: { 'pts.inactive': inactive } }, etag: title, availability: 'available' as const, committed: true, index_pending: false };
  return result;
}
function page(tasks: TaskView[], next: string | null = null) { return { tasks: structuredClone(tasks), diagnostics: [], next_cursor: next, order_etag: 'order' }; }
function mount() { render(<QueryClientProvider client={createQueryClient()}><Tracker /></QueryClientProvider>); }
async function openProject() { mount(); await userEvent.click(await screen.findByRole('button', { name: 'Личное' })); }
beforeEach(() => {
  vi.resetAllMocks();
  const stored = new Map<string, string>();
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); }, removeItem: (key: string) => { stored.delete(key); }, clear: () => stored.clear() });
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  api.bootstrap.mockResolvedValue({ projects: [project], personal_project_id: id });
  api.getDashboard.mockResolvedValue({ sections: [], total: 0, partial: false, diagnostics: [], next_cursor: null });
  api.listTasks.mockResolvedValue(page([]));
});
afterEach(() => { vi.unstubAllGlobals(); });

describe('Inactive task categories', () => {
  it('keeps independent sizes, carries the legacy preference forward, and validates all before writing', async () => {
    localStorage.setItem(TASK_PAGE_SIZE_KEY, '7');
    for (const category of ['active', 'inactive', 'idea', 'completed', 'dashboard'] as const) expect(readTaskPageSize(category)).toBe(7);
    localStorage.setItem(TASK_PAGE_SIZES_KEY, '{bad'); expect(readTaskPageSize('inactive')).toBe(7);
    render(<TaskDisplaySettings />);
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Открытые задачи' }), { target: { value: '2' } });
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Неактивные задачи' }), { target: { value: '3' } });
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Идеи' }), { target: { value: '6' } });
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Завершённые задачи' }), { target: { value: '4' } });
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Задачи в обзоре' }), { target: { value: '5' } });
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить количество' }));
    expect(['active', 'inactive', 'idea', 'completed', 'dashboard'].map(category => readTaskPageSize(category as 'active'))).toEqual([2, 3, 6, 4, 5]);
    const saved = localStorage.getItem(TASK_PAGE_SIZES_KEY);
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Неактивные задачи' }), { target: { value: '1.5' } });
    fireEvent.submit(screen.getByRole('spinbutton', { name: 'Открытые задачи' }).closest('form')!);
    expect(await screen.findByRole('alert')).toHaveTextContent('целое число');
    expect(localStorage.getItem(TASK_PAGE_SIZES_KEY)).toBe(saved);
    await act(async () => { saveTaskPageSize(8, 'completed'); });
    expect(readTaskPageSize('active')).toBe(2); expect(readTaskPageSize('inactive')).toBe(3); expect(readTaskPageSize('completed')).toBe(8); expect(readTaskPageSize('dashboard')).toBe(5);
    const storage = vi.spyOn(localStorage, 'setItem').mockImplementation(() => { throw new Error('full'); });
    expect(() => saveTaskPageSizes({ active: 10, inactive: 20, idea: 2, completed: 30, dashboard: 40 })).toThrow();
    expect(readTaskPageSize('active')).toBe(2); expect(readTaskPageSize('completed')).toBe(8); storage.mockRestore();
  });

  it('separates inactive roots, gives completed status precedence and paginates categories independently', async () => {
    saveTaskPageSizes({ active: 1, inactive: 2, idea: 2, completed: 1, dashboard: 4 });
    const active = [task('Активная1'), task('Активная2')], inactive = [task('Пауза1', true), task('Пауза2', true), task('Пауза3', true)], completed = [task('Готовая1', true, true), task('Готовая2', false, true)];
    const child = task('Дочерняя', true); child.task.parent_task_id = inactive[0].task.id;
    api.listTasks.mockResolvedValue(page([...inactive, child, ...active, ...completed]));
    await openProject();
    const open = await screen.findByRole('list', { name: 'Открытые задачи' });
    expect(within(open).getAllByRole('listitem')).toHaveLength(1);
    expect(screen.queryByRole('button', { name: 'Пауза1' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Неактивные (3)' }));
    const paused = screen.getByRole('list', { name: 'Неактивные задачи' });
    expect(within(paused).getAllByRole('listitem')).toHaveLength(2);
    expect(within(paused).getByLabelText('Номер задачи: 3')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Дочерняя' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить следующие неактивные задачи' }));
    expect(within(paused).getAllByRole('listitem')).toHaveLength(3);
    expect(within(open).getAllByRole('listitem')).toHaveLength(1);
    await userEvent.click(screen.getByRole('button', { name: 'Завершённые (2)' }));
    expect(within(screen.getByRole('list', { name: 'Завершённые задачи' })).getAllByRole('listitem')).toHaveLength(1);
    expect(screen.getByLabelText('Номер задачи: 6')).toBeVisible();
    const positions = projectTaskPositions([...inactive, child, ...active, ...completed]);
    expect(positions.get(inactive[0].task.id)).toBe(3); expect(positions.has(child.task.id)).toBe(false);
    expect(projectTaskPositions([...inactive, ...active], false).has(inactive[0].task.id)).toBe(false);
  });

  it('loads all pages before numbering inactive tasks, including when initial pages contain only active roots', async () => {
    saveTaskPageSize(1);
    const first = task('Первая'), second = task('Вторая'), later = task('Поздняя'), paused = task('Отложенная', true);
    let finish: (value: ReturnType<typeof page>) => void = () => {};
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => cursor ? new Promise(resolve => { finish = resolve; }) : page([first, second], 'next'));
    await openProject(); await screen.findByRole('button', { name: 'Первая' });
    expect(api.listTasks).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole('button', { name: 'Неактивные (0)' }));
    await screen.findByText('Загружаем неактивные задачи…');
    expect(screen.queryByRole('list', { name: 'Неактивные задачи' })).not.toBeInTheDocument();
    await act(async () => { finish(page([paused, later])); });
    const list = await screen.findByRole('list', { name: 'Неактивные задачи' });
    expect(within(list).getByLabelText('Номер задачи: 4')).toBeVisible();
    expect(projectTaskPositions([first, second, paused, later]).get(paused.task.id)).toBe(4);
  });

  it('refreshes project category membership after the inactive flag changes and keeps the overview limit separate', async () => {
    saveTaskPageSizes({ active: 1, inactive: 2, idea: 2, completed: 3, dashboard: 4 });
    const item = task('Меняет категорию'); api.listTasks.mockImplementation(async () => page([item]));
    await openProject(); await screen.findByRole('button', { name: item.task.title });
    await waitFor(() => expect(api.getDashboard).toHaveBeenCalledWith(expect.objectContaining({ limit: 4 })));
    item.task.extensions['pts.inactive'] = true;
    await userEvent.click(screen.getByTitle('Обновить задачи'));
    await screen.findByRole('button', { name: 'Неактивные (1)' });
    expect(screen.queryByRole('list', { name: 'Открытые задачи' })).not.toBeInTheDocument();
    expect(screen.getByText('Нет активных задач верхнего уровня')).toBeVisible();
    await userEvent.click(screen.getByRole('button', { name: 'Неактивные (1)' }));
    expect(await screen.findByRole('button', { name: item.task.title })).toBeVisible();
    item.task.extensions['pts.inactive'] = false;
    await userEvent.click(screen.getByTitle('Обновить задачи'));
    expect(await screen.findByRole('list', { name: 'Открытые задачи' })).toBeVisible();
    await act(async () => { saveTaskPageSize(8, 'inactive'); });
    expect(readTaskPageSize('dashboard')).toBe(4);
  });

  it('separates ideas with independent limits, stable numbering and completed precedence', async () => {
    saveTaskPageSizes({ active: 1, inactive: 1, idea: 1, completed: 1, dashboard: 4 });
    const active = task('Работа'), paused = task('Позже', true), idea = task('Задумка'), second = task('Другая задумка'), done = task('Воплощённая идея', false, true);
    for (const view of [idea, second, done]) view.task.extensions['pts.idea'] = true;
    const child = task('Дочерняя идея'); child.task.extensions['pts.idea'] = true; child.task.parent_task_id = idea.task.id;
    api.listTasks.mockResolvedValue(page([second, paused, child, done, active, idea]));
    await openProject();
    await screen.findByRole('button', { name: 'Работа' });
    expect(screen.queryByRole('button', { name: 'Другая задумка' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Идеи (2)' }));
    const ideas = screen.getByRole('list', { name: 'Идеи' });
    expect(within(ideas).getAllByRole('listitem')).toHaveLength(1);
    expect(within(ideas).getByRole('button', { name: 'Другая задумка' })).toBeVisible();
    expect(within(ideas).getByLabelText('Номер задачи: 3')).toBeVisible();
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить следующие идеи' }));
    expect(within(ideas).getAllByRole('listitem')).toHaveLength(2);
    expect(screen.queryByRole('button', { name: 'Дочерняя идея' })).not.toBeInTheDocument();
    expect(within(screen.getByRole('list', { name: 'Открытые задачи' })).getAllByRole('listitem')).toHaveLength(1);
    await userEvent.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    expect(within(screen.getByRole('list', { name: 'Завершённые задачи' })).getByLabelText('Номер задачи: 5')).toBeVisible();
    const positions = projectTaskPositions([second, paused, child, done, active, idea]);
    expect(positions.get(idea.task.id)).toBe(4); expect(positions.has(child.task.id)).toBe(false);
    expect(projectTaskPositions([second, active], false).has(second.task.id)).toBe(false);
  });

  it('loads all raw pages before numbering ideas and retains other category preferences', async () => {
    saveTaskPageSize(1);
    const first = task('Первая'), second = task('Вторая'), later = task('Поздняя'), idea = task('Замысел'); idea.task.extensions['pts.idea'] = true;
    let finish: (value: ReturnType<typeof page>) => void = () => {};
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => cursor ? new Promise(resolve => { finish = resolve; }) : page([first, second], 'next'));
    await openProject(); await screen.findByRole('button', { name: 'Первая' });
    await userEvent.click(screen.getByRole('button', { name: 'Идеи (0)' }));
    await screen.findByText('Загружаем идеи…');
    expect(screen.queryByRole('list', { name: 'Идеи' })).not.toBeInTheDocument();
    await act(async () => { finish(page([idea, later])); });
    expect(within(await screen.findByRole('list', { name: 'Идеи' })).getByLabelText('Номер задачи: 4')).toBeVisible();
    await act(async () => { saveTaskPageSize(8, 'idea'); });
    expect(readTaskPageSize('active')).toBe(1); expect(readTaskPageSize('inactive')).toBe(1); expect(readTaskPageSize('idea')).toBe(8); expect(readTaskPageSize('dashboard')).toBe(1);
  });

});
