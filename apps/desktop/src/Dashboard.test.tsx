import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { Tracker, createQueryClient } from './App';
import { calendarDay } from './DashboardView';
import type { Dashboard, DashboardQuery, ProjectView, TaskPatch, TaskView } from '../../../packages/contracts';

const api = vi.hoisted(() => ({ bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), getTask: vi.fn(), patchTask: vi.fn(), updateTask: vi.fn(), createTask: vi.fn() }));
vi.mock('./bridge', async importOriginal => ({ ...await importOriginal<typeof import('./bridge')>(), ...api, isDesktop: true }));
const timestamp = '2026-12-01T10:00:00Z';
const personalId = 'c0d45116-cba7-4a46-903e-5a6bf80661f4';
const projectId = '64f54ed3-43be-4c7e-afad-bf7cc3038925';
function project(id: string, name: string): ProjectView { return { project_id: id, name, canonical_path: `/tmp/${name}`, availability: 'available', etag: 'project', diagnostics: [], project: { schema_version: 1, id, name, description: '', created_at: timestamp, updated_at: timestamp, archived_at: null, revision: 1 } }; }
function task(title: string, owner = personalId): TaskView { return { task: { schema_version: 2, id: crypto.randomUUID(), project_id: owner, parent_task_id: null, title, description: '', outcome: '', status: 'doing', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: timestamp, updated_at: timestamp, completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'one', availability: 'available', committed: true, index_pending: false }; }
let projects: ProjectView[];
let tasks: TaskView[];
function dashboard(items = tasks, key = 'doing'): Dashboard { return { sections: items.length ? [{ key, tasks: structuredClone(items), count: items.length }] : [], total: items.length, partial: false, diagnostics: [], next_cursor: null }; }
function mount() { return render(<QueryClientProvider client={createQueryClient()}><Tracker /></QueryClientProvider>); }
beforeEach(() => {
  vi.resetAllMocks();
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  projects = [project(personalId, 'Личное'), project(projectId, 'Проект A')]; tasks = [task('Личная подготовка'), task('Работа проекта', projectId)];
  api.bootstrap.mockImplementation(async () => ({ projects: structuredClone(projects), personal_project_id: personalId }));
  api.getDashboard.mockImplementation(async (query: DashboardQuery) => dashboard(tasks, query.view === 'all' ? 'all' : 'doing'));
  api.listTasks.mockImplementation(async (id: string) => ({ tasks: structuredClone(tasks.filter(item => item.task.project_id === id)), diagnostics: [], next_cursor: null, order_etag: 'order' }));
  api.getTask.mockImplementation(async (_project: string, id: string) => structuredClone(tasks.find(item => item.task.id === id)));
  api.patchTask.mockImplementation(async (item: TaskView, patch: TaskPatch) => { const changed = { ...item, etag: 'two', task: { ...item.task, ...patch } } as TaskView; tasks = tasks.map(task => task.task.id === item.task.id ? changed : task); return structuredClone(changed); });
  api.updateTask.mockImplementation(async (item: TaskView, done: boolean) => { const changed = { ...item, etag: 'two', task: { ...item.task, status: done ? 'done' : 'todo' } } as TaskView; tasks = tasks.filter(task => task.task.id !== item.task.id); return changed; });
  api.createTask.mockImplementation(async (owner: string, title: string) => { const created = task(title, owner); tasks.push(created); return structuredClone(created); });
});
describe('P04 common task overview', () => {
  it('starts on Today, shows personal and project tasks and independent dates without calling them overdue', async () => {
    tasks[0].task.planned_on = '2020-01-02'; tasks[1].task.status = 'waiting'; tasks[1].task.due = { kind: 'date', date: '2030-01-02' };
    mount();
    expect(screen.getByRole('heading', { level: 1, name: 'Сегодня' })).toBeVisible();
    const row = (await screen.findByRole('button', { name: 'Личная подготовка' })).closest('li')!;
    expect(within(row).getByText(/Было запланировано на/)).toBeVisible();
    expect(within(row).queryByText(/Просрочен/)).not.toBeInTheDocument();
    const other = screen.getByRole('button', { name: 'Работа проекта' }).closest('li')!;
    expect(within(other).getByText('Проект A')).toBeVisible(); expect(within(other).getByText('Ожидание')).toBeVisible(); expect(within(other).getByText(/Срок:/)).toBeVisible();
    expect(api.getDashboard).toHaveBeenCalledWith(expect.objectContaining({ view: 'today', timezone: Intl.DateTimeFormat().resolvedOptions().timeZone }));
    expect(api.getDashboard.mock.calls[0][0]).not.toHaveProperty('date');
  });
  it('opens whole row in the owning project and returns to the original overview with its filters', async () => {
    const user = userEvent.setup(); mount(); await screen.findByRole('button', { name: 'Работа проекта' });
    await user.click(screen.getByRole('button', { name: 'Все задачи' }));
    await user.click(screen.getByRole('checkbox', { name: 'Отменённые' }));
    await waitFor(() => expect(api.getDashboard).toHaveBeenLastCalledWith(expect.objectContaining({ view: 'all', filters: { include_done: true, statuses: ['todo', 'doing', 'waiting', 'canceled'] } })));
    await user.click(screen.getByRole('button', { name: 'Работа проекта' }).closest('li')!);
    expect(await screen.findByRole('heading', { level: 1, name: 'Работа проекта' })).toBeVisible();
    expect(api.getTask).toHaveBeenCalledWith(projectId, tasks[1].task.id);
    await user.click(screen.getByRole('button', { name: 'Назад: Все задачи' }));
    expect(screen.getByRole('heading', { level: 1, name: 'Все задачи' })).toBeVisible();
    expect(screen.getByRole('checkbox', { name: 'Отменённые' })).toBeChecked();
  });
  it('completes only the selected owner task and refreshes the overview; checkbox does not open a card', async () => {
    tasks[1].task.outcome = 'Готово'; const user = userEvent.setup(); mount(); const original = tasks[1];
    await user.click(await screen.findByRole('checkbox', { name: 'Завершить: Работа проекта' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Работа проекта' })).not.toBeInTheDocument());
    expect(api.updateTask).toHaveBeenCalledWith(expect.objectContaining({ task: expect.objectContaining({ project_id: projectId, id: original.task.id }) }), true, expect.any(String));
    expect(screen.getByRole('heading', { level: 1, name: 'Сегодня' })).toBeVisible(); expect(api.getTask).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: 'Личная подготовка' })).toBeVisible();
  });
  it('preserves dirty card while navigating overviews and refreshes dashboard after saving', async () => {
    const user = userEvent.setup(); mount(); await user.click(await screen.findByRole('button', { name: 'Работа проекта' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Мой черновик');
    await user.click(screen.getByRole('button', { name: 'Предстоящие' }));
    const dialog = screen.getByRole('alertdialog'); await user.click(within(dialog).getByRole('button', { name: 'Остаться' }));
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Мой черновик');
    await user.click(screen.getByRole('button', { name: 'Сохранить изменения' }));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalled());
    expect(await screen.findByRole('heading', { level: 1, name: 'Сегодня' })).toBeVisible();
    await screen.findByRole('button', { name: 'Работа проекта' });
    expect(api.getDashboard.mock.calls.length).toBeGreaterThan(1);
  });
  it('shows archived and readonly tasks but disables both row and card writes', async () => {
    projects[1].project!.archived_at = timestamp;
    projects[0].availability = 'read_only';
    const user = userEvent.setup(); mount(); await user.click(await screen.findByRole('button', { name: 'Все задачи' }));
    await user.click(screen.getByRole('checkbox', { name: 'Архивные проекты' }));
    await waitFor(() => expect(api.getDashboard).toHaveBeenLastCalledWith(expect.objectContaining({ include_archived: true })));
    expect(screen.getByRole('checkbox', { name: 'Завершить: Работа проекта' })).toBeDisabled(); expect(screen.getByRole('checkbox', { name: 'Завершить: Личная подготовка' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: 'Работа проекта' }));
    expect(screen.getByRole('textbox', { name: 'Описание' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Сохранить изменения' })).toBeDisabled();
  });
  it('merges section pagination without duplicates and shows partial diagnostics', async () => {
    api.getDashboard.mockImplementation(async (query: DashboardQuery) => query.cursor ? dashboard([tasks[1]]) : { ...dashboard([tasks[0]]), next_cursor: 'page-two', partial: true, diagnostics: [{ code: 'IO_ERROR', message: 'Диск недоступен', path: '/tmp/offline' }] });
    const user = userEvent.setup(); mount(); await user.click(await screen.findByRole('button', { name: 'Загрузить следующие задачи' }));
    await screen.findByRole('button', { name: 'Работа проекта' });
    expect(screen.getAllByRole('heading', { name: 'В работе' })).toHaveLength(1);
    expect(screen.getByText(/Показана доступная часть/)).toBeVisible();
    await user.click(screen.getByText('Проблемы файлов (1)')); expect(screen.getByText('Диск недоступен')).toBeVisible();
  });
  it('keeps new undated personal tasks reachable even outside Today and polls external changes', async () => {
    api.getDashboard.mockImplementation(async () => dashboard(tasks.filter(item => item.task.status === 'doing')));
    api.createTask.mockImplementation(async (owner: string, title: string) => { const created = task(title, owner); created.task.status = 'todo'; tasks.push(created); return structuredClone(created); });
    const user = userEvent.setup(); mount(); await screen.findByRole('button', { name: 'Работа проекта' });
    await user.type(screen.getByRole('textbox', { name: 'Название задачи' }), 'Новая личная{Enter}');
    await screen.findByRole('button', { name: 'Открыть добавленную задачу' }); expect(screen.queryByRole('button', { name: 'Новая личная' })).not.toBeInTheDocument(); expect(api.createTask).toHaveBeenCalledWith(personalId, 'Новая личная', expect.any(String));
    await user.click(screen.getByRole('button', { name: 'Открыть добавленную задачу' }));
    expect(screen.getByRole('heading', { name: 'Новая личная', level: 1 })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Назад: Сегодня' }));
    tasks[0].task.title = 'Изменено агентом';
    await screen.findByRole('button', { name: 'Изменено агентом' }, { timeout: 3500 });
  });
  it('shows future calendar groups and keeps all-only toggles out of upcoming requests', async () => {
    api.getDashboard.mockImplementation(async (query: DashboardQuery) => dashboard(tasks, query.view === 'upcoming' ? '2030-01-02' : 'all'));
    const user = userEvent.setup(); mount(); await screen.findByRole('button', { name: 'Работа проекта' });
    await user.click(screen.getByRole('button', { name: 'Все задачи' }));
    await user.click(screen.getByRole('checkbox', { name: 'Завершённые' }));
    await user.click(screen.getByRole('checkbox', { name: 'Архивные проекты' }));
    await user.click(screen.getByRole('button', { name: 'Предстоящие' }));
    expect(await screen.findByRole('heading', { name: /2 января 2030/ })).toBeVisible();
    expect(api.getDashboard).toHaveBeenLastCalledWith({ view: 'upcoming', timezone: Intl.DateTimeFormat().resolvedOptions().timeZone, limit: 20 });
    expect(screen.queryByRole('checkbox', { name: 'Архивные проекты' })).not.toBeInTheDocument();
  });
  it('labels ideas in All and shows completed status when an idea is finished', async () => {
    tasks[0].task.extensions['pts.idea'] = true;
    tasks[1].task.extensions['pts.idea'] = true; tasks[1].task.status = 'done';
    const user = userEvent.setup(); mount();
    await user.click(await screen.findByRole('button', { name: 'Все задачи' }));
    const idea = (await screen.findByRole('button', { name: 'Личная подготовка' })).closest('li')!;
    expect(within(idea).getByText('Идея · В работе')).toBeVisible();
    const done = screen.getByRole('button', { name: 'Работа проекта' }).closest('li')!;
    expect(within(done).getByText('Готово')).toBeVisible();
    expect(within(done).queryByText(/Идея/)).not.toBeInTheDocument();
  });
  it('does not claim there are no tasks when every result is unavailable', async () => {
    api.getDashboard.mockResolvedValue({ ...dashboard([]), partial: true, diagnostics: [{ code: 'IO_ERROR', message: 'Диск недоступен', path: '/tmp/offline' }] });
    mount(); await screen.findByText(/Показана доступная часть/);
    expect(screen.queryByText('На сегодня задач нет')).not.toBeInTheDocument();
  });
  it('shows load failure with retry and uses calendar timezone without shifting date-only values', async () => {
    api.getDashboard.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Служба недоступна' });
    const user = userEvent.setup(); mount(); await screen.findByText('Служба недоступна');
    expect(screen.queryByText('На сегодня задач нет')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Повторить загрузку' })); await screen.findByRole('button', { name: 'Работа проекта' });
    expect(calendarDay(new Date('2026-12-01T20:00:00Z'), 'Asia/Yekaterinburg')).toBe('2026-12-02');
    expect(calendarDay(new Date('2026-12-01T20:00:00Z'), 'America/Los_Angeles')).toBe('2026-12-01');
    fireEvent.click(screen.getByRole('button', { name: 'Сегодня' }));
  });
});
