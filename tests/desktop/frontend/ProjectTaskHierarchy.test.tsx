import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { Tracker, createQueryClient } from '../../../apps/desktop/src/App';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import { projectRootTasks, projectTaskPositions } from '../../../apps/desktop/src/TaskList';

const api = vi.hoisted(() => ({ bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), getTask: vi.fn(), reorderTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));
const projectId = '79b85c73-2137-4550-9da2-e1b3e87d56fc';
const stamp = '2026-12-09T10:00:00Z';
const project = { project_id: projectId, name: 'Личное', canonical_path: '', availability: 'available', etag: 'project', diagnostics: [], project: { schema_version: 1, id: projectId, name: 'Личное', description: '', created_at: stamp, updated_at: stamp, archived_at: null, revision: 1 } };
function task(title: string, parent: TaskView | null = null, status: TaskView['task']['status'] = 'todo'): TaskView {
  const result = { task: { schema_version: 2, id: crypto.randomUUID(), project_id: projectId, parent_task_id: parent?.task.id ?? null, title, description: '', outcome: '', status, priority: 'none' as const, planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: status === 'done' ? stamp : null, deleted_at: null, revision: 1, extensions: {} }, etag: title, availability: 'available' as const, committed: true, index_pending: false };
  return result;
}
let views: TaskView[];
function page(tasks: TaskView[], next: string | null = null) { return { tasks: structuredClone(tasks), diagnostics: [], next_cursor: next, order_etag: 'order' }; }
async function openProject() {
  render(<QueryClientProvider client={createQueryClient()}><Tracker /></QueryClientProvider>);
  await userEvent.click(await screen.findByRole('button', { name: 'Личное' }));
  await screen.findByRole('heading', { name: 'Личное', level: 1 });
  await waitFor(() => expect(api.listTasks).toHaveBeenCalled());
}
beforeEach(() => {
  vi.resetAllMocks();
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  views = [];
  api.bootstrap.mockResolvedValue({ projects: [project], personal_project_id: projectId });
  api.getDashboard.mockResolvedValue({ sections: [], total: 0, partial: false, diagnostics: [], next_cursor: null });
  api.listTasks.mockImplementation(async () => page(views));
  api.getTask.mockImplementation(async (_project: string, id: string) => structuredClone(views.find(view => view.task.id === id)));
  api.reorderTask.mockResolvedValue({ project_id: projectId, order_etag: 'order' });
});

describe('Project task hierarchy', () => {
  it('lists and numbers roots only, reorders visible roots and keeps children inside their parent cards', async () => {
    const parent = task('Родитель'), child = task('Ребёнок', parent), nested = task('Внук', child);
    const finishedChild = task('Готовый ребёнок', parent, 'done'), second = task('Второй'), finished = task('Готовый корень', null, 'done');
    views = [parent, child, nested, finishedChild, second, finished];
    const user = userEvent.setup(); await openProject();
    const list = await screen.findByRole('list', { name: 'Открытые задачи' });
    expect(within(list).getAllByRole('listitem')).toHaveLength(2);
    expect(screen.queryByRole('button', { name: 'Ребёнок' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Внук' })).not.toBeInTheDocument();
    expect(within(list).getByLabelText('Номер задачи: 1')).toBeVisible();
    expect(within(list).getByLabelText('Номер задачи: 2')).toBeVisible();
    fireEvent.keyDown(screen.getByRole('button', { name: 'Второй' }), { key: 'ArrowUp', altKey: true });
    await waitFor(() => expect(api.reorderTask).toHaveBeenCalledWith(expect.objectContaining({ task_id: second.task.id, target_task_id: parent.task.id, expected_order_etag: 'order', placement: 'before' })));
    await user.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    expect(within(screen.getByRole('list', { name: 'Завершённые задачи' })).getByLabelText('Номер задачи: 3')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Готовый ребёнок' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Родитель' }));
    expect(await screen.findByRole('heading', { name: 'Подзадачи (2)' })).toBeVisible();
    expect(screen.getByLabelText('Номер задачи: 1')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Готовый ребёнок' })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Внук' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Ребёнок' }));
    expect(await screen.findByRole('heading', { name: 'Подзадачи (1)' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Внук' })).toBeVisible();
    expect(screen.queryByLabelText(/Номер задачи:/)).not.toBeInTheDocument();
  });

  it('does not promote a child whose parent is on a later page or claim that the project is empty', async () => {
    const parent = task('Поздний родитель'), child = task('Ранняя подзадача', parent); views = [child, parent];
    let finishPage: (value: ReturnType<typeof page>) => void = () => {};
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => cursor ? new Promise(resolve => { finishPage = resolve; }) : page([child], 'next'));
    const user = userEvent.setup(); await openProject();
    expect(await screen.findByText('На загруженных страницах нет открытых задач верхнего уровня')).toBeVisible();
    expect(screen.queryByText('Пока нет задач')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Ранняя подзадача' })).not.toBeInTheDocument();
    finishPage(page([parent]));
    await screen.findByRole('button', { name: 'Поздний родитель' });
    expect(screen.queryByRole('button', { name: 'Ранняя подзадача' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Поздний родитель' }));
    expect(await screen.findByRole('button', { name: 'Ранняя подзадача' })).toBeVisible();
  });

  it('exposes an orphan after a complete load but keeps it hidden if the next page fails', async () => {
    const missing = task('Отсутствующий'), child = task('Без родителя', missing); views = [child];
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => {
      if (cursor) throw { code: 'IO_ERROR', message: 'Страница не загрузилась', retryable: true, field_errors: {}, request_id: null, current: null };
      return page([child], 'next');
    });
    const user = userEvent.setup(); await openProject();
    await screen.findByText('Страница не загрузилась');
    expect(screen.queryByRole('button', { name: 'Без родителя' })).not.toBeInTheDocument();
    api.listTasks.mockImplementation(async () => page([child]));
    await user.click(screen.getByTitle('Обновить задачи'));
    expect(await screen.findByRole('button', { name: 'Без родителя' })).toBeVisible();
    expect(screen.getByLabelText('Номер задачи: 1')).toBeVisible();
  });

  it('keeps deleted parents out of the list and recovers their children without changing the saved hierarchy', () => {
    const parent = task('Удалённый'); parent.task.deleted_at = stamp;
    const child = task('Сохранённая подзадача', parent), nested = task('Её ребёнок', child), root = task('Корень');
    const records = [parent, child, nested, root];
    expect(projectRootTasks(records, false)).toEqual([root]);
    expect(projectRootTasks(records, true)).toEqual([child, root]);
    expect(projectTaskPositions(records)).toEqual(new Map([[child.task.id, 1], [root.task.id, 2]]));
    expect(child.task.parent_task_id).toBe(parent.task.id);
  });
});
