import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { Tracker, createQueryClient } from '../../../apps/desktop/src/App';
import type { ApiError, ProjectView, TaskView } from '../../../apps/desktop/src/bridge';
import type { TaskPatch, CreateTask, ReorderTask } from '../../../apps/desktop/src/contracts';
import { descendantIds, projectParents } from '../../../apps/desktop/src/hierarchy';
import { TaskList } from '../../../apps/desktop/src/TaskList';
import { TaskDragProvider } from '../../../apps/desktop/src/TaskDrag';

const api = vi.hoisted(() => ({ desktopTrayAvailable: vi.fn(), hideMainToTray: vi.fn(), bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), createTask: vi.fn(), updateTask: vi.fn(), reorderTask: vi.fn(), patchTask: vi.fn(), moveTaskToProject: vi.fn(), getTask: vi.fn(), connectProject: vi.fn(), chooseProjectFolder: vi.fn(), claimProjectActivation: vi.fn(), listenProjectActivation: vi.fn(), validateProjectActivation: vi.fn(), finishProjectActivation: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));

const personalId = '25a206c4-df43-4901-943e-aeb909c1dc6e';
const projectId = '79b85c73-2137-4550-9da2-e1b3e87d56fc';
const timestamp = '2026-11-28T10:00:00Z';
function project(id: string, name: string): ProjectView {
  return { project_id: id, name, canonical_path: `/tmp/projects/${name}`, availability: 'available', etag: 'project-etag', diagnostics: [], project: { schema_version: 1, id, name, description: '', created_at: timestamp, updated_at: timestamp, archived_at: null, revision: 1 } };
}
function task(title: string, owner = personalId): TaskView {
  return { task: { schema_version: 2, id: crypto.randomUUID(), project_id: owner, parent_task_id: null, title, description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: timestamp, updated_at: timestamp, completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'etag-one', availability: 'available', committed: true, index_pending: false };
}
function apiError(code: ApiError['code'], message: string): ApiError {
  return { code, message, retryable: true, request_id: null, field_errors: {}, current: null };
}
let projectViews: ProjectView[];
let taskViews: TaskView[];
function mount(client = createQueryClient()) {
  return render(<QueryClientProvider client={client}><Tracker /></QueryClientProvider>);
}
async function ready() {
  await userEvent.click(await screen.findByRole('button', { name: 'Личное' }));
  await screen.findByRole('heading', { name: 'Личное', level: 1 });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Добавить задачу' })).toBeEnabled());
}

describe('terminal project activation', () => {
  const session = {
    database: { context: 'db-context', database_id: 'db-id', available: true, path: '/tmp/test.db', schema_version: 1, message: null },
    observed: null, error: null, adopt: vi.fn(),
  };
  const intent = { id: 'terminal-request', project_id: projectId, expires_in_ms: 5000 };
  beforeEach(() => {
    api.claimProjectActivation.mockResolvedValue(null);
    api.listenProjectActivation.mockResolvedValue(vi.fn());
    api.validateProjectActivation.mockResolvedValue(true);
    api.finishProjectActivation.mockResolvedValue('opened');
  });
  function mountSession() {
    return render(<QueryClientProvider client={createQueryClient()}><Tracker databaseSession={session} /></QueryClientProvider>);
  }

  it('claims a cold-start request and acknowledges the rendered project', async () => {
    api.claimProjectActivation.mockResolvedValueOnce(intent);
    api.finishProjectActivation.mockImplementation(async () => {
      expect(screen.getByRole('heading', { name: 'PaintIt', level: 1 })).toBeVisible();
    });
    mountSession();
    await screen.findByRole('heading', { name: 'PaintIt', level: 1 });
    expect(api.claimProjectActivation).toHaveBeenCalledWith('db-context');
    await waitFor(() => expect(api.finishProjectActivation).toHaveBeenCalledExactlyOnceWith('db-context', intent.id, true));
  });

  it('preserves the open draft and rejects the terminal request when saving fails', async () => {
    taskViews.push(task('Задача с черновиком'));
    mountSession();
    await ready();
    await userEvent.click(await screen.findByRole('button', { name: 'Задача с черновиком' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value: 'Сохраняемый черновик' } });
    api.patchTask.mockRejectedValueOnce(apiError('IO_ERROR', 'Диск недоступен'));
    api.claimProjectActivation.mockResolvedValueOnce(intent);
    act(() => api.listenProjectActivation.mock.calls[0][0]());
    await waitFor(() => expect(api.finishProjectActivation).toHaveBeenCalledExactlyOnceWith('db-context', intent.id, false));
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Сохраняемый черновик');
    expect(screen.queryByRole('heading', { name: 'PaintIt', level: 1 })).not.toBeInTheDocument();
  });

  it('refuses a stale ticket when the navigation gate rechecks it', async () => {
    api.claimProjectActivation.mockResolvedValueOnce(intent);
    api.validateProjectActivation.mockResolvedValueOnce(false);
    mountSession();
    await waitFor(() => expect(api.finishProjectActivation).toHaveBeenCalledExactlyOnceWith('db-context', intent.id, false));
    expect(screen.queryByRole('heading', { name: 'PaintIt', level: 1 })).not.toBeInTheDocument();
  });

  it('keeps the saved card inert until the delayed final activation check returns', async () => {
    taskViews.push(task('Задача с черновиком'));
    mountSession();
    await ready();
    await userEvent.click(await screen.findByRole('button', { name: 'Задача с черновиком' }));
    const description = screen.getByRole('textbox', { name: 'Описание' });
    fireEvent.change(description, { target: { value: 'Сохранить перед переходом' } });
    let validate!: (answer: boolean) => void;
    api.validateProjectActivation.mockReturnValueOnce(new Promise<boolean>(resolve => { validate = resolve; }));
    api.claimProjectActivation.mockResolvedValueOnce(intent);
    act(() => api.listenProjectActivation.mock.calls[0][0]());
    await waitFor(() => expect(api.validateProjectActivation).toHaveBeenCalledOnce());
    expect(api.patchTask.mock.calls[0][1]).toEqual({ description: 'Сохранить перед переходом' });
    expect(description.closest('[inert]')).not.toBeNull();
    expect(api.finishProjectActivation).not.toHaveBeenCalled();
    await act(async () => validate(true));
    await screen.findByRole('heading', { name: 'PaintIt', level: 1 });
    expect(api.finishProjectActivation).toHaveBeenCalledExactlyOnceWith('db-context', intent.id, true);
  });
});

beforeEach(() => {
  vi.resetAllMocks();
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  Object.defineProperty(window, 'scrollY', { configurable: true, value: 0 });
  projectViews = [project(personalId, 'Личное'), project(projectId, 'PaintIt')];
  taskViews = [];
  api.getDashboard.mockResolvedValue({ sections: [], total: 0, partial: false, diagnostics: [], next_cursor: null });
  api.bootstrap.mockImplementation(async () => ({ projects: structuredClone(projectViews), personal_project_id: personalId }));
  api.listTasks.mockImplementation(async (id: string) => ({ tasks: structuredClone(taskViews.filter(view => view.task.project_id === id)), diagnostics: [], next_cursor: null, order_etag: 'order-one' }));
  api.reorderTask.mockImplementation(async (request: ReorderTask) => {
    const source = taskViews.find(view => view.task.id === request.task_id)!;
    taskViews = taskViews.filter(view => view.task.id !== source.task.id);
    const anchor = taskViews.findIndex(view => view.task.id === request.target_task_id);
    taskViews.splice(anchor + (request.placement === 'after' ? 1 : 0), 0, source);
    return { project_id: request.project_id, order_etag: 'order-two' };
  });
  api.createTask.mockImplementation(async (id: string, title: string, _requestId: string, fields?: Partial<CreateTask>) => { const created = task(title, id); created.task.parent_task_id = fields?.parent_task_id ?? null; taskViews.push(created); return structuredClone(created); });
  api.getTask.mockImplementation(async (_projectId: string, taskId: string) => { const found = taskViews.find(item => item.task.id === taskId); if (!found) throw apiError('NOT_FOUND', 'Задача не найдена'); return structuredClone(found); });
  api.patchTask.mockImplementation(async (view: TaskView, patch: TaskPatch) => { const updated = { ...view, etag: 'card-saved', task: { ...view.task, ...patch, revision: view.task.revision + 1 } } as TaskView; taskViews = taskViews.map(item => item.task.id === view.task.id ? updated : item); return structuredClone(updated); });
  api.moveTaskToProject.mockImplementation(async (view: TaskView, target: string) => {
    const moved = { ...view, etag: 'moved', task: { ...view.task, project_id: target, parent_task_id: null, revision: view.task.revision + 1 } };
    taskViews = taskViews.map(item => item.task.id === view.task.id ? moved : item);
    return structuredClone(moved);
  });
  api.updateTask.mockImplementation(async (view: TaskView, done: boolean) => { const updated: TaskView = { ...view, etag: 'etag-two', task: { ...view.task, status: done ? 'done' : 'todo', completed_at: done ? timestamp : null, revision: 2 } }; taskViews = taskViews.map(item => item.task.id === view.task.id ? updated : item); return structuredClone(updated); });
  api.chooseProjectFolder.mockResolvedValue(null);
  api.desktopTrayAvailable.mockResolvedValue(false);
});

describe('desktop tray', () => {
  it('omits the hide action when the tray backend did not start', async () => {
    mount();
    await ready();
    expect(api.desktopTrayAvailable).toHaveBeenCalledOnce();
    expect(screen.queryByRole('button', { name: 'Свернуть в трей' })).not.toBeInTheDocument();
    expect(api.hideMainToTray).not.toHaveBeenCalled();
  });

  it('keeps the dedicated hide action out of the sidebar when the tray is available', async () => {
    api.desktopTrayAvailable.mockResolvedValue(true);
    mount();
    await ready();
    expect(screen.queryByRole('button', { name: 'Свернуть в трей' })).not.toBeInTheDocument();
    expect(api.hideMainToTray).not.toHaveBeenCalled();
  });
});

describe('moving tasks between projects', () => {
  async function openMoveCard(owner = personalId) {
    taskViews = [task('Перенос между проектами', owner)];
    const client = createQueryClient();
    mount(client);
    await userEvent.click(await screen.findByRole('button', { name: owner === personalId ? 'Личное' : 'PaintIt' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Перенос между проектами' }));
    const selector = screen.getByRole('button', { name: 'Перенести в пространство' });
    const destination = owner === personalId ? 'PaintIt' : 'Личное';
    await userEvent.click(selector);
    const panel = within(screen.getByRole('dialog', { name: 'Перенести в пространство' }));
    await userEvent.type(panel.getByRole('searchbox', { name: 'Поиск пространства' }), destination);
    await userEvent.click(panel.getByRole('option', { name: destination }));
    expect(selector).toHaveTextContent(destination);
    expect(api.moveTaskToProject).not.toHaveBeenCalled();
    return { client, description: screen.getByRole('textbox', { name: 'Описание' }), move: screen.getByRole('button', { name: 'Перенести задачу' }) };
  }
  it('flushes the card, locks edits, and opens it under the destination from the receipt', async () => {
    const { client, description, move } = await openMoveCard(projectId);
    fireEvent.change(description, { target: { value: 'Сохранить перед переносом' } });
    const persistMove = api.moveTaskToProject.getMockImplementation()!;
    let finish!: () => void;
    api.moveTaskToProject.mockImplementationOnce((...args) => new Promise(resolve => {
      finish = () => resolve(persistMove(...args));
    }));
    move.focus();
    await userEvent.keyboard('{Enter}');
    await waitFor(() => expect(api.moveTaskToProject).toHaveBeenCalledOnce());
    expect(api.moveTaskToProject.mock.calls[0]).toEqual([
      expect.objectContaining({ etag: 'card-saved', task: expect.objectContaining({ project_id: projectId, description: 'Сохранить перед переносом' }) }),
      personalId, expect.any(String),
    ]);
    expect(description.closest('[inert]')).not.toBeNull();
    fireEvent.change(description, { target: { value: 'Не должно сохраниться' } });
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(description).toHaveValue('Сохранить перед переносом');
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    await act(async () => finish());
    const reopened = screen.getByRole('textbox', { name: 'Описание' });
    expect(reopened).not.toBe(description);
    expect(reopened).toHaveValue('Сохранить перед переносом');
    expect(screen.getByRole('button', { name: 'Личное' })).toHaveAttribute('aria-current', 'page');
    expect(invalidate.mock.calls).toEqual([
      [{ queryKey: ['tasks', projectId], exact: true }], [{ queryKey: ['tasks', personalId], exact: true }], [{ queryKey: ['dashboard'] }],
    ]);
    await userEvent.click(screen.getByRole('button', { name: 'Назад к пространству' }));
    await userEvent.click(screen.getByRole('button', { name: 'PaintIt' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Перенос между проектами' })).not.toBeInTheDocument());
  });
  it('preserves the draft when saving fails and keeps the saved source when moving fails', async () => {
    const { description, move } = await openMoveCard();
    fireEvent.change(description, { target: { value: 'Мой черновик' } });
    api.patchTask.mockRejectedValueOnce(apiError('IO_ERROR', 'Диск недоступен'));
    fireEvent.click(move);
    expect(await screen.findByText('Диск недоступен')).toBeVisible();
    expect(api.moveTaskToProject).not.toHaveBeenCalled();
    expect(description).toHaveValue('Мой черновик');
    api.moveTaskToProject.mockRejectedValueOnce(apiError('IO_ERROR', 'Проект временно недоступен'));
    await waitFor(() => expect(move).toBeEnabled());
    fireEvent.click(move);
    expect(await screen.findByText('Проект временно недоступен')).toBeVisible();
    expect(description.closest('[inert]')).toBeNull();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toBe(description);
    expect(taskViews[0].task).toMatchObject({ project_id: personalId, description: 'Мой черновик' });
    const failed = api.moveTaskToProject.mock.calls[0];
    fireEvent.click(move);
    await waitFor(() => expect(api.moveTaskToProject).toHaveBeenCalledTimes(2));
    expect(api.moveTaskToProject.mock.calls[1]).toEqual(failed);
  });
  it('keeps unsaved text in the source card when the same task moves remotely', async () => {
    const { client, description, move } = await openMoveCard();
    const source = taskViews[0];
    fireEvent.change(description, { target: { value: 'Сохранить этот текст' } });
    api.getTask.mockRejectedValue(apiError('NOT_FOUND', 'Задача больше не в этом проекте'));
    await act(async () => { await client.refetchQueries({ queryKey: ['task', personalId, source.task.id] }); });
    expect(await screen.findByText('Задача больше не в этом проекте')).toBeVisible();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toBe(description);
    expect(description).toHaveValue('Сохранить этот текст');
    expect(move).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'PaintIt' }));
    expect(screen.getByRole('heading', { name: 'Перенос между проектами' })).toBeVisible();
    expect(description).toHaveValue('Сохранить этот текст');
  });
  it('keeps edits added after a lost move reply when the old address refuses to save', async () => {
    const { description, move } = await openMoveCard();
    const persistMove = api.moveTaskToProject.getMockImplementation()!;
    api.moveTaskToProject.mockImplementationOnce(async (...args) => {
      await persistMove(...args);
      throw apiError('IO_ERROR', 'Ответ переноса потерян');
    });
    fireEvent.click(move);
    expect(await screen.findByText('Ответ переноса потерян')).toBeVisible();
    expect(taskViews[0].task.project_id).toBe(projectId);
    fireEvent.change(description, { target: { value: 'Текст после переноса' } });
    api.patchTask.mockRejectedValueOnce(apiError('NOT_FOUND', 'Исходная задача больше недоступна'));
    fireEvent.click(move);
    expect(await screen.findByText('Исходная задача больше недоступна')).toBeVisible();
    expect(description).toHaveValue('Текст после переноса');
    expect(api.moveTaskToProject).toHaveBeenCalledOnce();
  });
  it('moves an internal row to a writable sidebar project and ignores external and same-project drops', async () => {
    const readOnly = project(crypto.randomUUID(), 'Только чтение');
    readOnly.availability = 'read_only';
    readOnly.canonical_path = '/tmp/projects/PaintIt/readonly';
    projectViews.push(readOnly);
    taskViews = [task('Перетащить в проект')];
    mount();
    await ready();
    await userEvent.click(screen.getByRole('button', { name: 'Развернуть пространство: PaintIt' }));
    const row = (await screen.findByRole('button', { name: 'Перетащить в проект' })).closest('li')!;
    const target = screen.getByRole('button', { name: 'PaintIt' });
    const dataTransfer = { setData: vi.fn(), getData: vi.fn(() => taskViews[0].task.id), effectAllowed: '', dropEffect: '' };
    fireEvent.drop(target, { dataTransfer });
    fireEvent.dragStart(row, { dataTransfer });
    fireEvent.drop(screen.getByRole('button', { name: 'Личное' }), { dataTransfer });
    fireEvent.drop(screen.getByRole('button', { name: 'Только чтение' }), { dataTransfer });
    expect(api.moveTaskToProject).not.toHaveBeenCalled();
    fireEvent.dragOver(target, { dataTransfer });
    fireEvent.drop(target, { dataTransfer });
    await screen.findByRole('heading', { name: 'Перетащить в проект' });
    expect(api.moveTaskToProject).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ etag: 'etag-one' }), projectId, expect.any(String));
    expect(dataTransfer.getData).not.toHaveBeenCalled();
    expect(api.reorderTask).not.toHaveBeenCalled();
    expect(api.patchTask).not.toHaveBeenCalled();
  });
});

describe('P02 task interface', () => {
  it('keeps the existing project screen and refresh control stable during background polling', async () => {
    taskViews = [task('Тихое обновление')];
    const client = createQueryClient();
    render(<QueryClientProvider client={client}><Tracker /></QueryClientProvider>);
    await ready();
    const rowBefore = await screen.findByRole('button', { name: 'Тихое обновление' });
    const refresh = screen.getByRole('button', { name: 'Обновить задачи' });
    let reply!: (value: unknown) => void;
    api.bootstrap.mockImplementationOnce(() => new Promise(resolve => { reply = resolve; }));
    let polling!: Promise<void>;
    await act(async () => { polling = client.refetchQueries({ queryKey: ['projects'], exact: true }); });
    expect(refresh).toBeEnabled();
    expect(refresh.querySelector('svg')?.getAttribute('class')).not.toContain('spinning');
    expect(screen.getByRole('button', { name: 'Тихое обновление' })).toBe(rowBefore);
    expect(screen.queryByText('Открываем локальные проекты…')).not.toBeInTheDocument();
    await act(async () => { reply({ projects: structuredClone(projectViews), personal_project_id: personalId }); await polling; });
    expect(screen.getByRole('button', { name: 'Тихое обновление' })).toBe(rowBefore);
    client.clear();
  });
  it('creates a saved task by button, opens its card and selects the generated title', async () => {
    const user = userEvent.setup(); mount(); await ready();
    expect(screen.queryByRole('textbox', { name: 'Название задачи' })).not.toBeInTheDocument();
    const headingHeader = screen.getByRole('heading', { name: 'Личное', level: 1 }).closest('header')!;
    expect(within(headingHeader).getAllByRole('button', { name: 'Добавить задачу' })).toHaveLength(1);
    await user.click(screen.getByRole('button', { name: 'Добавить задачу' }));
    const input = await screen.findByRole('textbox', { name: 'Название' });
    expect(input).toHaveValue('Задача 1'); expect(input).toHaveFocus();
    expect((input as HTMLInputElement).selectionStart).toBe(0);
    expect((input as HTMLInputElement).selectionEnd).toBe(8);
    expect(api.createTask).toHaveBeenCalledWith(personalId, 'Задача 1', expect.any(String));
  });

  it('reuses the create request after an error and isolates attempts by project', async () => {
    api.createTask.mockRejectedValueOnce(apiError('IO_ERROR', 'Ответ службы потерян'));
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Добавить задачу' }));
    await screen.findByText('Ответ службы потерян');
    const firstRequestId = api.createTask.mock.calls[0][2];
    await user.click(screen.getByRole('button', { name: 'PaintIt' }));
    await user.click(screen.getByRole('button', { name: 'Добавить задачу' }));
    await screen.findByRole('textbox', { name: 'Название' });
    await user.click(screen.getByRole('button', { name: 'Личное' }));
    await user.click(screen.getByRole('button', { name: 'Добавить задачу' }));
    await screen.findByRole('textbox', { name: 'Название' });
    expect(api.createTask.mock.calls[2][2]).toBe(firstRequestId);
    expect(api.createTask.mock.calls[1][0]).toBe(projectId);
  });

  it('keeps the card open on a completion conflict and reopens only the accepted current version', async () => {
    const initial = task('Проверить контракт'); initial.task.outcome = 'Контракт проверен'; taskViews = [initial];
    api.patchTask.mockImplementationOnce(async () => {
      const remote = { ...initial, etag: 'external-version', task: { ...initial.task, description: 'Изменено извне', status: 'done' as const, completed_at: timestamp, revision: 2 } };
      taskViews = [remote]; throw { ...apiError('CONFLICT', 'Файл изменён другим процессом'), current: remote };
    });
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Проверить контракт' }));
    await user.click(screen.getByRole('button', { name: 'Завершить задачу' }));
    expect(await screen.findByText('Ваша версия отличается от обновлённой. Какую сохранить?')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Назад к пространству' })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Принять обновлённую' }));
    await user.click(screen.getByRole('button', { name: 'Открыть задачу' }));
    await waitFor(() => expect(api.patchTask.mock.calls[1]).toEqual([expect.objectContaining({ etag: 'external-version' }), { status: 'todo' }, expect.any(String)]));
  });

  it('reuses a completion request ID after a lost response from the card', async () => {
    const prepared = task('Не дублировать операцию'); prepared.task.outcome = 'Готово'; taskViews = [prepared];
    api.patchTask.mockRejectedValueOnce(apiError('IO_ERROR', 'Нет ответа'));
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Не дублировать операцию' }));
    await user.click(screen.getByRole('button', { name: 'Завершить задачу' }));
    await screen.findByText('Нет ответа');
    await user.click(screen.getByRole('button', { name: 'Завершить задачу' }));
    await screen.findByRole('button', { name: 'Завершённые (1)' });
    expect(api.patchTask.mock.calls[1][2]).toBe(api.patchTask.mock.calls[0][2]);
  });

  it('validates Unicode title length in the saved card', async () => {
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Добавить задачу' }));
    const input = await screen.findByRole('textbox', { name: 'Название' });
    fireEvent.change(input, { target: { value: '😀'.repeat(300) } });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1), { timeout: 2000 });
    fireEvent.change(input, { target: { value: '😀'.repeat(301) } });
    expect(screen.getByRole('alert')).toHaveTextContent('300 символов');
    await new Promise(resolve => setTimeout(resolve, 1100));
    expect(api.patchTask).toHaveBeenCalledTimes(1);
  });

  it('native picker cancellation preserves the typed path and never connects a project', async () => {
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Подключить пространство' }));
    const dialog = screen.getByRole('dialog');
    await user.type(within(dialog).getByRole('textbox', { name: 'Папка пространства' }), '/tmp/my project');
    await user.click(within(dialog).getByRole('button', { name: 'Выбрать папку…' }));
    await waitFor(() => expect(api.chooseProjectFolder).toHaveBeenCalledOnce());
    expect(within(dialog).getByRole('textbox', { name: 'Папка пространства' })).toHaveValue('/tmp/my project');
    expect(api.connectProject).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole('button', { name: 'Отмена' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('explains a project connection conflict without task-version advice and keeps the selected path', async () => {
    api.connectProject.mockRejectedValue(apiError('CONFLICT', 'Обнаружена копия project ID или другой проект по этому пути'));
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Подключить пространство' }));
    const dialog = screen.getByRole('dialog');
    const input = within(dialog).getByRole('textbox', { name: 'Папка пространства' });
    await user.type(input, '/tmp/testproject');
    await user.click(within(dialog).getByRole('button', { name: 'Подключить' }));
    const alert = await within(dialog).findByRole('alert');
    expect(alert).toHaveTextContent('Конфликт подключения пространства');
    expect(alert).toHaveTextContent('Обнаружена копия project ID или другой проект по этому пути');
    expect(alert).toHaveTextContent('Проверьте выбранную папку и путь уже подключённого пространства.');
    expect(alert).not.toHaveTextContent('Задача уже изменилась');
    expect(alert).not.toHaveTextContent('Обновите список');
    expect(input).toHaveValue('/tmp/testproject');
  });

  it('read-only projects block mutations and expose actual file diagnostics', async () => {
    projectViews[0].availability = 'read_only';
    projectViews[0].diagnostics = [{ path: '/tmp/Личное/.tasks/tasks/broken.json', code: 'VALIDATION_ERROR', message: 'Повреждён JSON' }];
    const user = userEvent.setup(); mount();
    await user.click(await screen.findByRole('button', { name: 'Личное' }));
    await screen.findByRole('heading', { name: 'Личное', level: 1 });
    expect(screen.getByRole('button', { name: 'Добавить задачу' })).toBeDisabled();
    await user.click(screen.getByText('Проблемы файлов (1)'));
    expect(screen.getByText('/tmp/Личное/.tasks/tasks/broken.json')).toBeVisible();
    expect(screen.getByText('Повреждён JSON')).toBeVisible();
  });
  it('polls agent changes in the project list without a creation draft', async () => {
    mount(); await ready(); taskViews = [task('Добавлено агентом')];
    await screen.findByRole('button', { name: 'Добавлено агентом' }, { timeout: 3500 });
    expect(screen.queryByRole('textbox', { name: 'Название задачи' })).not.toBeInTheDocument();
  });

  it('restarts an expired pagination cursor without discarding the task draft', async () => {
    const first = task('Первая страница');
    api.listTasks.mockResolvedValueOnce({ tasks: [first], diagnostics: [], next_cursor: 'old-cursor' });
    let rejectPage: (reason: unknown) => void = () => {};
    api.listTasks.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectPage = reject; }));
    taskViews = [task('Актуальный список')];
    mount(); await ready();
    await waitFor(() => expect(api.listTasks).toHaveBeenCalledTimes(2));
    rejectPage(apiError('CURSOR_EXPIRED', 'Список изменён агентом'));
    await screen.findByRole('button', { name: 'Актуальный список' });
    expect(api.listTasks.mock.calls[1][1]).toBe('old-cursor');
    expect(api.listTasks.mock.calls[2][1]).toBeUndefined();
  });

});


describe('Project and task hierarchy', () => {
  it('uses the nearest canonical parent with path-segment boundaries and personal root', () => {
    const root = project('root', 'root'); root.canonical_path = '/work/app';
    const child = project('child', 'child'); child.canonical_path = '/work/app/child';
    const grandchild = project('grandchild', 'grandchild'); grandchild.canonical_path = '/work/app/child/src';
    const unrelated = project('unrelated', 'unrelated'); unrelated.canonical_path = '/work/application';
    const personal = project('personal', 'personal'); personal.canonical_path = '/work/app/personal';
    const parents = projectParents([root, child, grandchild, unrelated, personal], 'personal');
    expect(parents.get('child')).toBe('root'); expect(parents.get('grandchild')).toBe('child');
    expect(parents.get('root')).toBeNull(); expect(parents.get('unrelated')).toBeNull(); expect(parents.get('personal')).toBeNull();
  });

  it('excludes descendants from parent choices even when the edited parent is on an unloaded page', () => {
    const child = task('Child'), grandchild = task('Grandchild');
    child.task.parent_task_id = 'unloaded-parent'; grandchild.task.parent_task_id = child.task.id;
    expect(descendantIds([child, grandchild], 'unloaded-parent')).toEqual(new Set(['unloaded-parent', child.task.id, grandchild.task.id]));
  });

  it('shows only projects in the sidebar and expanding a parent never loads its tasks', async () => {
    const nested = project('nested-project', 'Вложенный'); nested.canonical_path = projectViews[1].canonical_path + '/nested'; projectViews.push(nested);
    taskViews = [task('Задача главной области'), task('Скрытая задача проекта', projectId)];
    const user = userEvent.setup(); mount(); await ready();
    const sidebar = screen.getByRole('navigation', { name: 'Список пространств' });
    expect(within(sidebar).queryByRole('button', { name: 'Вложенный' })).not.toBeInTheDocument();
    expect(within(sidebar).queryByRole('button', { name: 'Развернуть пространство: Личное' })).not.toBeInTheDocument();
    await user.click(within(sidebar).getByRole('button', { name: 'Развернуть пространство: PaintIt' }));
    expect(within(sidebar).getByRole('button', { name: 'Вложенный' })).toBeVisible();
    expect(within(sidebar).queryByRole('button', { name: 'Развернуть пространство: Вложенный' })).not.toBeInTheDocument();
    expect(within(sidebar).queryByText('Задача главной области')).not.toBeInTheDocument();
    expect(within(sidebar).queryByText('Скрытая задача проекта')).not.toBeInTheDocument();
    expect(api.listTasks.mock.calls.every(call => call[0] === personalId)).toBe(true);
    await user.click(within(sidebar).getByRole('button', { name: 'Вложенный' }));
    await screen.findByRole('heading', { name: 'Вложенный', level: 1 });
    await user.click(within(sidebar).getByRole('button', { name: 'Свернуть пространство: PaintIt' }));
    expect(within(sidebar).queryByRole('button', { name: 'Вложенный' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Обновить задачи' }));
    await waitFor(() => expect(api.bootstrap.mock.calls.length).toBeGreaterThanOrEqual(2));
    expect(within(sidebar).queryByRole('button', { name: 'Вложенный' })).not.toBeInTheDocument();
  });

  it('reveals all ancestors when a nested project is connected and selected', async () => {
    const nested = project('nested-project', 'Вложенный'); nested.canonical_path = projectViews[1].canonical_path + '/nested'; projectViews.push(nested);
    const child = project('new-project', 'Новый подпроект'); child.canonical_path = nested.canonical_path + '/child';
    api.connectProject.mockImplementation(async () => { projectViews.push(child); return structuredClone(child); });
    const user = userEvent.setup(); mount(); await ready();
    const sidebar = screen.getByRole('navigation', { name: 'Список пространств' });
    expect(within(sidebar).queryByRole('button', { name: 'Вложенный' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Подключить пространство' }));
    const dialog = screen.getByRole('dialog');
    await user.type(within(dialog).getByRole('textbox', { name: 'Папка пространства' }), child.canonical_path);
    await user.click(within(dialog).getByRole('button', { name: 'Подключить' }));
    await screen.findByRole('heading', { name: 'Новый подпроект', level: 1 });
    expect(await within(sidebar).findByRole('button', { name: 'Новый подпроект' })).toHaveAttribute('aria-current', 'page');
    expect(within(sidebar).getByRole('button', { name: 'Свернуть пространство: PaintIt' })).toHaveAttribute('aria-expanded', 'true');
    expect(within(sidebar).getByRole('button', { name: 'Свернуть пространство: Вложенный' })).toHaveAttribute('aria-expanded', 'true');
  });

});

describe('Task card', () => {
  it('saves description and optional deadline and can remove the deadline', async () => {
    const initial = task('Карточка'); initial.task.due = { kind: 'date', date: '2026-12-01' }; taskViews = [initial];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Карточка' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Проверить результат');
    fireEvent.click(screen.getByLabelText('Дедлайн'));
    fireEvent.click(screen.getByRole('button', { name: '20.12.2026' }));
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledWith(expect.objectContaining({ etag: 'etag-one' }), { description: 'Проверить результат', due: { kind: 'date', date: '2026-12-20' } }, expect.any(String)));
    await user.click(screen.getByLabelText('Дедлайн'));
    await user.click(screen.getByRole('button', { name: 'Убрать дедлайн' }));
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(2), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask.mock.calls[1][1]).toEqual({ due: null }));
  });

  it('preserves an existing datetime when only description changes', async () => {
    const initial = task('Точное время'); initial.task.due = { kind: 'datetime', at: '2026-12-20T15:00:00Z', timezone: 'Asia/Yekaterinburg' }; taskViews = [initial];
    const user = userEvent.setup(); mount(); await ready(); await user.click(await screen.findByRole('button', { name: 'Точное время' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Текст');
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask.mock.calls[0][1]).toEqual({ description: 'Текст' }));
    expect(taskViews[0].task.due).toEqual(initial.task.due);
  });

  it('keeps the edited draft and replays the original request after a lost response', async () => {
    taskViews = [task('Черновик карточки')];
    api.patchTask.mockRejectedValueOnce(apiError('IO_ERROR', 'Ответ сохранения потерян'));
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Черновик карточки' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Мой черновик');
    await screen.findByText('Ответ сохранения потерян', {}, { timeout: 2000 });
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Мой черновик');
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Описание' }), { key: 'Enter', ctrlKey: true });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    expect(api.patchTask.mock.calls[0][0].etag).toBe('etag-one');
    expect(api.patchTask.mock.calls[1][2]).toBe(api.patchTask.mock.calls[0][2]);
  });

  it('saves dirty parent edits before immediately opening a created child', async () => {
    const initial = task('Родитель карточки'); taskViews = [initial];
    const user = userEvent.setup(); mount(); await ready(); await user.click(await screen.findByRole('button', { name: 'Родитель карточки' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Описание родителя');
    await user.click(screen.getByRole('button', { name: 'Добавить подзадачу' }));
    await screen.findByRole('textbox', { name: 'Название' });
    expect(taskViews.find(item => item.task.id === initial.task.id)?.task.description).toBe('Описание родителя');
    expect(api.createTask).toHaveBeenCalledWith(personalId, 'Задача 1', expect.any(String), { parent_task_id: initial.task.id });
  });

});

describe('Task card concurrency and drafts', () => {
  it('explicitly rebases edited fields onto the conflict version and saves with its etag', async () => {
    const initial = task('Старое название'); taskViews = [initial];
    const external = { ...initial, etag: 'latest-etag', task: { ...initial.task, title: 'Новое название извне', description: 'Внешнее описание', due: { kind: 'date' as const, date: '2027-01-03' } } };
    api.patchTask.mockImplementationOnce(async () => { taskViews = [external]; throw { ...apiError('CONFLICT', 'Изменено извне'), current: external }; });
    const user = userEvent.setup(); mount(); await ready(); await user.click(await screen.findByRole('button', { name: 'Старое название' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Моя правка');
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    expect(await screen.findByText('Внешнее описание')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Сохранить мои правки' }));
    expect(screen.getByRole('heading', { name: 'Новое название извне', level: 1 })).toBeVisible();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Моя правка');
    expect(screen.getByLabelText('Дедлайн')).toHaveTextContent('03.01.2027');
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(2), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    expect(api.patchTask.mock.calls[1][0].etag).toBe('latest-etag');
    expect(api.patchTask.mock.calls[1][1]).toEqual({ description: 'Моя правка' });
  });

  it('creates a saved child with selected generated title and preserves its parent', async () => {
    const initial = task('Родитель'); taskViews = [initial];
    const user = userEvent.setup(); mount(); await ready(); await user.click(await screen.findByRole('button', { name: 'Родитель' }));
    expect(screen.queryByRole('textbox', { name: 'Новая подзадача' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Добавить подзадачу' }));
    const title = await screen.findByRole('textbox', { name: 'Название' });
    expect(title).toHaveValue('Задача 1'); expect(title).toHaveFocus();
    expect(api.createTask).toHaveBeenCalledWith(personalId, 'Задача 1', expect.any(String), { parent_task_id: initial.task.id });
  });

  it('detaches a child explicitly without changing its description or deadline', async () => {
    const parent = task('Предок'), child = task('Дочерняя'); child.task.parent_task_id = parent.task.id; taskViews = [parent, child];
    const user = userEvent.setup(); mount(); await ready();
    expect(screen.queryByRole('button', { name: 'Дочерняя' })).not.toBeInTheDocument();
    await user.click(await screen.findByRole('button', { name: 'Предок' }));
    await user.click(await screen.findByRole('button', { name: 'Дочерняя' }));
    await user.click(screen.getByLabelText('Родительская задача'));
    const picker = screen.getByRole('dialog', { name: 'Родительская задача' });
    const search = within(picker).getByRole('searchbox');
    await user.type(search, '1');
    expect(within(picker).getByText(/Предок/)).toBeVisible();
    await user.clear(search);
    await user.type(search, 'несуществующая задача');
    expect(within(picker).queryByText(/Предок/)).not.toBeInTheDocument();
    await user.click(within(picker).getByText('Без родительской задачи'));
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask.mock.calls[0][1]).toEqual({ parent_task_id: null }));
    expect(screen.getByRole('heading', { name: 'Дочерняя', level: 1 })).toBeVisible();
  });

  it('returns to the project after saving a later-page card and shows its saved value on reopening', async () => {
    const first = task('Первая'), later = task('Вторая страница'); taskViews = [first, later];
    api.listTasks.mockImplementation(async (_id: string, cursor?: string) => ({ tasks: structuredClone(cursor ? [taskViews[1]] : [taskViews[0]]), diagnostics: [], next_cursor: cursor ? null : 'next' }));
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Вторая страница' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Обновление');
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1));
    await user.click(screen.getByRole('button', { name: 'Назад к пространству' }));
    await screen.findByRole('heading', { name: 'Личное', level: 1 });
    await user.click(await screen.findByRole('button', { name: 'Вторая страница' }));
    expect(screen.queryByText('Задача изменилась вне карточки. Ваш черновик сохранён; при сохранении проверим версию.')).not.toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Обновление');
    expect(api.getTask).toHaveBeenCalledWith(personalId, later.task.id);
  });

  it('disables editing after a task is deleted externally while retaining the draft', async () => {
    const initial = task('Удалят снаружи'); taskViews = [initial];
    api.patchTask.mockRejectedValue(apiError('IO_ERROR', 'Запись недоступна'));
    const user = userEvent.setup(); mount(); await ready(); await user.click(await screen.findByRole('button', { name: 'Удалят снаружи' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Черновик');
    taskViews = [{ ...initial, etag: 'deleted', task: { ...initial.task, deleted_at: timestamp } }];
    await screen.findByText('Задача перемещена в корзину. Редактирование недоступно.', {}, { timeout: 3500 });
    expect(screen.queryByRole('button', { name: 'Сохранить изменения' })).not.toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Черновик');
  });
});

describe('Unavailable project visibility', () => {
  it('hides and restores a missing folder without stealing selection', async () => {
    mount(); await ready(); projectViews[0].availability = 'unavailable';
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Личное' })).not.toBeInTheDocument(), { timeout: 3500 });
    expect(screen.getByRole('heading', { name: 'PaintIt', level: 1 })).toBeVisible();
    projectViews[0].availability = 'available';
    await screen.findByRole('button', { name: 'Личное' }, { timeout: 3500 });
    expect(screen.getByRole('heading', { name: 'PaintIt', level: 1 })).toBeVisible();
  });

  it('promotes an available child when its parent is hidden and restores the hierarchy', async () => {
    const child = project('child-project', 'Доступный подпроект'); child.canonical_path = projectViews[1].canonical_path + '/child'; projectViews.push(child);
    const user = userEvent.setup(); mount(); await ready();
    expect(screen.queryByRole('button', { name: 'Доступный подпроект' })).not.toBeInTheDocument();
    projectViews[1].availability = 'unavailable';
    await screen.findByRole('button', { name: 'Доступный подпроект' }, { timeout: 3500 });
    expect(screen.queryByRole('button', { name: 'PaintIt' })).not.toBeInTheDocument();
    projectViews[1].availability = 'available';
    await screen.findByRole('button', { name: 'PaintIt' }, { timeout: 3500 });
    expect(screen.queryByRole('button', { name: 'Доступный подпроект' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Развернуть пространство: PaintIt' }));
    expect(screen.getByRole('button', { name: 'Доступный подпроект' })).toBeVisible();
  });

  it('keeps read-only and unsupported-schema projects visible', async () => {
    projectViews[0].availability = 'read_only'; projectViews[1].availability = 'schema_unsupported';
    const missing = project('missing', 'Недоступный'); missing.availability = 'unavailable'; projectViews.push(missing);
    mount();
    await screen.findByRole('button', { name: 'Личное' });
    expect(screen.getByRole('button', { name: 'PaintIt' })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Недоступный' })).not.toBeInTheDocument();
  });

  it('retains cached visible projects when fetching the entire list fails', async () => {
    mount(); await ready();
    api.bootstrap.mockRejectedValue(apiError('IO_ERROR', 'Служба не ответила'));
    await screen.findByText('Служба не ответила', {}, { timeout: 3500 });
    expect(screen.getByRole('button', { name: 'Личное' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'PaintIt' })).toBeVisible();
    expect(screen.queryByText('Нет доступных пространств')).not.toBeInTheDocument();
  });

  it('preserves a dirty card in the vanished project and never mixes fallback project tasks', async () => {
    api.patchTask.mockRejectedValue(apiError('IO_ERROR', 'Запись недоступна'));
    const original = task('Исходная задача', projectId), child = task('Исходная подзадача', projectId); child.task.parent_task_id = original.task.id;
    taskViews = [original, child, task('Личная задача другого проекта')];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'PaintIt' }));
    await user.click(await screen.findByRole('button', { name: 'Исходная задача' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Несохранённое описание');
    projectViews[1].availability = 'unavailable';
    await screen.findByText('Папка пространства недоступна. Черновик сохранён; запись временно отключена.', {}, { timeout: 3500 });
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Несохранённое описание');
    expect(screen.getByRole('heading', { name: 'Исходная задача', level: 1 })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Сохранить изменения' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Добавить подзадачу' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Исходная подзадача' })).toBeVisible();
    expect(screen.getByLabelText('Родительская задача')).toBeDisabled();
    const writesBeforeRestore = api.patchTask.mock.calls.length;
    expect(writesBeforeRestore).toBeLessThanOrEqual(1);
    projectViews[1].availability = 'available';
    await waitFor(() => expect(screen.getByRole('textbox', { name: 'Описание' })).toBeEnabled(), { timeout: 3500 });
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Несохранённое описание');
    await user.click(screen.getByLabelText('Родительская задача'));
    expect(within(screen.getByRole('dialog', { name: 'Родительская задача' })).queryByText(/Личная задача другого проекта/)).not.toBeInTheDocument();
  });

  it('shows a useful empty state when all folders are unavailable', async () => {
    projectViews.forEach(project => { project.availability = 'unavailable'; });
    mount();
    expect(await screen.findByText('Нет доступных пространств')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Подключить пространство' })).toBeEnabled();
    expect(screen.queryByRole('textbox', { name: 'Название задачи' })).not.toBeInTheDocument();
    expect(api.listTasks).not.toHaveBeenCalled();
  });
});


describe('Task page and user responsibility', () => {
  it('opens a page inside main, keeps the sidebar and returns to the originating project', async () => {
    taskViews = [task('Страница пространства', projectId)];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'PaintIt' }));
    const open = await screen.findByRole('button', { name: 'Страница пространства' });
    Object.defineProperty(window, 'scrollY', { configurable: true, value: 440 });
    await user.click(open);
    const main = screen.getByRole('main');
    expect(within(main).getByRole('textbox', { name: 'Название' })).toHaveFocus();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: 'Название задачи' })).not.toBeInTheDocument();
    expect(screen.getByRole('navigation', { name: 'Список пространств' })).toBeVisible();
    await user.click(within(main).getByRole('button', { name: 'Назад к пространству' }));
    expect(screen.getByRole('heading', { name: 'PaintIt', level: 1 })).toBeVisible();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Страница пространства' })).toHaveFocus());
    expect(window.scrollTo).toHaveBeenLastCalledWith({ top: 440 });
  });

  it('edits the heading inline without leaving on Enter and Escape', async () => {
    taskViews = [task('Исходное название')];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Исходное название' }));
    const editor = screen.getByRole('textbox', { name: 'Название' });
    expect(editor).toHaveFocus();
    await user.clear(editor);
    await user.type(editor, 'Новое название{Escape}');
    expect(screen.getByRole('heading', { name: 'Новое название', level: 1 })).toBeVisible();
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Редактировать название' })).toHaveFocus();
    expect(api.patchTask).not.toHaveBeenCalled();
    await user.keyboard('{Enter}');
    expect(screen.getByRole('textbox', { name: 'Название' })).toHaveFocus();
    await user.keyboard(' ещё{Enter}');
    expect(screen.queryByRole('textbox', { name: 'Название' })).not.toBeInTheDocument();
    expect(api.patchTask).not.toHaveBeenCalled();
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1));
    expect(api.patchTask.mock.calls[0][1]).toEqual({ title: 'Новое название ещё' });
    taskViews[0].availability = 'read_only';
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Редактировать название' })).not.toBeInTheDocument(), { timeout: 3500 });
    expect(screen.getByRole('heading', { name: 'Новое название ещё', level: 1 })).toBeVisible();
    expect(screen.queryByRole('textbox', { name: 'Название' })).not.toBeInTheDocument();
  });

  it('returns to an available fallback without restoring the missing project scroll or task focus', async () => {
    taskViews = [task('Пропавший проект', projectId)];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'PaintIt' }));
    Object.defineProperty(window, 'scrollY', { configurable: true, value: 800 });
    await user.click(await screen.findByRole('button', { name: 'Пропавший проект' }));
    projectViews[1].availability = 'unavailable';
    await screen.findByText('Папка пространства недоступна. Черновик сохранён; запись временно отключена.', {}, { timeout: 3500 });
    await user.click(screen.getByRole('button', { name: 'Назад к пространству' }));
    expect(screen.getByRole('heading', { name: 'Личное', level: 1 })).toBeVisible();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Добавить задачу' })).toHaveFocus());
    expect(window.scrollTo).toHaveBeenLastCalledWith({ top: 0 });
  });

  it('saves edits to the original project before sidebar navigation', async () => {
    taskViews = [task('Защита переходов')]; const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Защита переходов' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Сохранить перед уходом');
    await user.click(screen.getByRole('button', { name: 'PaintIt' }));
    expect(await screen.findByRole('heading', { name: 'PaintIt', level: 1 })).toBeVisible();
    expect(api.patchTask.mock.calls[0][0].task.project_id).toBe(personalId);
    expect(taskViews[0].task.description).toBe('Сохранить перед уходом');
  });

  it('saves a dirty card before opening Connect', async () => {
    taskViews = [task('Подключение из карточки')];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Подключение из карточки' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Перед подключением');
    await user.click(screen.getByRole('button', { name: 'Подключить пространство' }));
    expect(await screen.findByRole('textbox', { name: 'Папка пространства' })).toBeVisible();
    expect(taskViews[0].task.description).toBe('Перед подключением');
    expect(api.createTask).not.toHaveBeenCalled();
  });

  it('persists and removes the user marker, keeps other extensions and displays it on task links', async () => {
    const initial = task('Отнести документы'); initial.task.extensions = { custom: { keep: 7 } }; taskViews = [initial];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Отнести документы' }));
    const checkbox = screen.getByRole('checkbox', { name: 'Задача для пользователя' });
    expect(checkbox).not.toBeChecked();
    await user.click(checkbox);
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1));
    await user.click(screen.getByRole('button', { name: 'Назад к пространству' }));
    await screen.findByRole('heading', { name: 'Личное', level: 1 });
    expect(api.patchTask.mock.calls[0][1]).toEqual({ extensions: { custom: { keep: 7 }, 'pts.requires_user': true } });
    expect(taskViews[0].task.status).toBe('todo');
    const taskLink = await screen.findByRole('button', { name: 'Отнести документы' });
    expect(within(taskLink.closest('li')!).getByRole('img', { name: 'Для пользователя' })).toBeVisible();
    await user.click(taskLink);
    expect(screen.getByRole('checkbox', { name: 'Задача для пользователя' })).toBeChecked();
    await user.click(screen.getByRole('checkbox', { name: 'Задача для пользователя' }));
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(2), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask.mock.calls[1][1]).toEqual({ extensions: { custom: { keep: 7 }, 'pts.requires_user': false } }));
  });

  it('shows user markers on completed, child and parent task links and disables the checkbox read-only', async () => {
    const parent = task('Родитель с пометкой'), child = task('Ребёнок с пометкой');
    parent.task.extensions = { 'pts.requires_user': true }; child.task.extensions = { 'pts.requires_user': true };
    parent.task.status = 'done'; child.task.parent_task_id = parent.task.id; taskViews = [parent, child];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    await user.click(await screen.findByRole('button', { name: 'Родитель с пометкой' }));
    const childLink = screen.getByRole('button', { name: 'Ребёнок с пометкой Для пользователя' });
    expect(within(childLink).getByRole('img', { name: 'Для пользователя' })).toBeVisible();
    await user.click(childLink);
    expect(screen.getByRole('button', { name: 'К родительской задаче: Родитель с пометкой Для пользователя' })).toBeVisible();
    projectViews[0].availability = 'read_only';
    await waitFor(() => expect(screen.getByRole('checkbox', { name: 'Задача для пользователя' })).toBeDisabled(), { timeout: 3500 });
    expect(screen.getByRole('checkbox', { name: 'Задача для пользователя' })).toBeChecked();
  });

  it('rebases only the edited marker onto newer extensions after a conflict', async () => {
    const initial = task('Конфликт пометки'); initial.task.extensions = { old: 1 }; taskViews = [initial];
    const external = { ...initial, etag: 'fresh-marker-etag', task: { ...initial.task, extensions: { old: 2, other: 'new', 'pts.requires_user': false } } };
    api.patchTask.mockImplementationOnce(async () => { taskViews = [external]; throw { ...apiError('CONFLICT', 'Внешняя правка'), current: external }; });
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Конфликт пометки' }));
    await user.click(screen.getByRole('checkbox', { name: 'Задача для пользователя' }));
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(1), { timeout: 2200 });
    await user.click(await screen.findByRole('button', { name: 'Сохранить мои правки' }));
    expect(screen.getByRole('checkbox', { name: 'Задача для пользователя' })).toBeChecked();
    await waitFor(() => expect(api.patchTask.mock.calls.length).toBeGreaterThanOrEqual(2), { timeout: 2200 });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    expect(api.patchTask.mock.calls[1][0].etag).toBe('fresh-marker-etag');
    expect(api.patchTask.mock.calls[1][1]).toEqual({ extensions: { old: 2, other: 'new', 'pts.requires_user': true } });
  });

  it('updates an untouched checkbox after an external agent change', async () => {
    const initial = task('Пометка от агента'); taskViews = [initial];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Пометка от агента' }));
    taskViews = [{ ...initial, etag: 'agent-change', task: { ...initial.task, extensions: { 'pts.requires_user': true } } }];
    await waitFor(() => expect(screen.getByRole('checkbox', { name: 'Задача для пользователя' })).toBeChecked(), { timeout: 3500 });
    expect(screen.queryByRole('button', { name: 'Сохранить изменения' })).not.toBeInTheDocument();
  });
});


describe('Project task order and row interaction', () => {
  function row(title: string) { return screen.getByRole('button', { name: title }).closest('li')!; }
  function transfer() { return { setData: vi.fn(), getData: vi.fn(), effectAllowed: '', dropEffect: '' }; }
  function drop(source: string, target: string, placement: 'before' | 'after' = 'before') {
    const dataTransfer = transfer();
    const targetRow = row(target);
    vi.spyOn(targetRow, 'getBoundingClientRect').mockReturnValue({ top: 0, height: 40 } as DOMRect);
    fireEvent.dragStart(row(source), { dataTransfer });
    for (const type of ['dragover', 'drop']) {
      const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientY: placement === 'before' ? 0 : 35 });
      Object.defineProperty(event, 'dataTransfer', { value: dataTransfer });
      fireEvent(targetRow, event);
    }
  }
  it('numbers rows and opens whitespace or deadline without a completion checkbox', async () => {
    const first = task('Первая'), second = task('Вторая'); first.task.outcome = 'Готово'; second.task.due = { kind: 'date', date: '2026-12-20' }; taskViews = [first, second];
    const user = userEvent.setup(); mount(); await ready();
    expect(within(row('Первая')).getByLabelText('Номер задачи: 1')).toHaveTextContent('1');
    expect(within(row('Вторая')).getByLabelText('Номер задачи: 2')).toHaveTextContent('2');
    expect(within(row('Первая')).queryByRole('checkbox')).not.toBeInTheDocument();
    expect(api.updateTask).not.toHaveBeenCalled();
    await user.click(within(row('Вторая')).getByLabelText('Дедлайн: 2026-12-20'));
    expect(screen.getByRole('heading', { name: 'Вторая', level: 1 })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Назад к пространству' }));
    await user.click(row('Вторая'));
    expect(screen.getByRole('heading', { name: 'Вторая', level: 1 })).toBeVisible();
  });
  it('persists a relative drop in a partial page, renumbers confirmed order, and suppresses the drop click', async () => {
    const first = task('Первая'), second = task('Вторая'), unloaded = task('Не загружена'); taskViews = [first, second, unloaded];
    api.listTasks.mockImplementation(async (_project: string, cursor?: string) => cursor ? new Promise(() => {}) : ({ tasks: structuredClone(taskViews.slice(0, 2)), diagnostics: [], next_cursor: 'more', order_etag: 'order-one' }));
    mount(); await ready();
    drop('Первая', 'Вторая', 'after');
    fireEvent.click(row('Вторая'));
    expect(screen.queryByRole('button', { name: 'Назад к пространству' })).not.toBeInTheDocument();
    await waitFor(() => expect(api.reorderTask).toHaveBeenCalledTimes(1));
    expect(api.reorderTask.mock.calls[0][0]).toEqual({ project_id: personalId, task_id: first.task.id, target_task_id: second.task.id, placement: 'after', expected_order_etag: 'order-one', request_id: expect.any(String) });
    await waitFor(() => expect(within(row('Вторая')).getByLabelText('Номер задачи: 1')).toBeVisible());
    expect(within(row('Первая')).getByLabelText('Номер задачи: 2')).toBeVisible();
    expect(taskViews.map(view => view.task.id)).toEqual([second.task.id, first.task.id, unloaded.task.id]);
    expect(screen.queryByRole('button', { name: 'Не загружена' })).not.toBeInTheDocument();
  });
  it('keeps order after failure and replays the same request when retrying', async () => {
    taskViews = [task('Первая'), task('Вторая')];
    api.reorderTask.mockRejectedValueOnce(apiError('IO_ERROR', 'Ответ перемещения потерян'));
    const user = userEvent.setup(); mount(); await ready();
    drop('Вторая', 'Первая');
    await screen.findByText('Ответ перемещения потерян');
    expect(within(row('Первая')).getByLabelText('Номер задачи: 1')).toBeVisible();
    expect(within(row('Вторая')).getByLabelText('Номер задачи: 2')).toBeVisible();
    const original = api.reorderTask.mock.calls[0][0];
    await user.click(screen.getByRole('button', { name: 'Повторить перемещение' }));
    await waitFor(() => expect(api.reorderTask).toHaveBeenCalledTimes(2));
    expect(api.reorderTask.mock.calls[1][0]).toEqual(original);
    await waitFor(() => expect(within(row('Вторая')).getByLabelText('Номер задачи: 1')).toBeVisible());
  });
  it('supports keyboard movement and continues numbering in completed tasks', async () => {
    const first = task('Первая'), second = task('Вторая'), done = task('Готово'); done.task.status = 'done'; taskViews = [first, second, done];
    const user = userEvent.setup(); mount(); await ready();
    const handle = screen.getByRole('button', { name: 'Первая' });
    handle.focus(); await user.keyboard('{Alt>}{ArrowDown}{/Alt}');
    await waitFor(() => expect(api.reorderTask).toHaveBeenCalledTimes(1));
    expect(api.reorderTask.mock.calls[0][0]).toMatchObject({ task_id: first.task.id, target_task_id: second.task.id, placement: 'after' });
    await waitFor(() => expect(within(row('Вторая')).getByLabelText('Номер задачи: 1')).toBeVisible());
    await waitFor(() => expect(screen.getByRole('button', { name: 'Первая' })).toHaveFocus());
    await user.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    expect(within(row('Готово')).getByLabelText('Номер задачи: 3')).toBeVisible();
  });
  it('cancels drag with Escape and refuses cross-section drops', async () => {
    const done = task('Готово'); done.task.status = 'done'; taskViews = [task('Первая'), task('Вторая'), done];
    const user = userEvent.setup(); mount(); await ready();
    const dataTransfer = transfer();
    fireEvent.dragStart(row('Вторая'), { dataTransfer });
    fireEvent.keyDown(window, { key: 'Escape' });
    fireEvent.drop(row('Первая'), { dataTransfer });
    expect(api.reorderTask).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    fireEvent.dragStart(row('Вторая'), { dataTransfer });
    fireEvent.drop(row('Готово'), { dataTransfer });
    fireEvent.dragEnd(row('Вторая'));
    expect(api.reorderTask).not.toHaveBeenCalled();
    expect(api.updateTask).not.toHaveBeenCalled();
  });
  it('shows an order conflict without renumbering and clears it after refreshing', async () => {
    taskViews = [task('Первая'), task('Вторая')];
    api.reorderTask.mockRejectedValueOnce(apiError('CONFLICT', 'Порядок обновлён другим агентом'));
    const user = userEvent.setup(); mount(); await ready();
    drop('Вторая', 'Первая');
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Порядок задач уже изменился');
    expect(within(row('Первая')).getByLabelText('Номер задачи: 1')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Повторить перемещение' })).not.toBeInTheDocument();
    await user.click(within(alert).getByRole('button', { name: 'Обновить задачи' }));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
  });
  it('keeps the drag-start version when the background list refreshes', () => {
    const first = task('Первая'), second = task('Вторая');
    const onMove = vi.fn();
    const props = { views: [first, second], startNumber: 1, label: 'Задачи', disabled: false, openingDisabled: false, onOpen: vi.fn(), onMove };
    const rendered = render(<TaskDragProvider disabled={false} onDrop={(source, _category, target, placement) => target && placement && onMove(source.view, target, placement, source.orderEtag)}><TaskList {...props} orderEtag="order-old" /></TaskDragProvider>);
    const dataTransfer = transfer();
    fireEvent.dragStart(row('Вторая'), { dataTransfer });
    rendered.rerender(<TaskDragProvider disabled={false} onDrop={(source, _category, target, placement) => target && placement && onMove(source.view, target, placement, source.orderEtag)}><TaskList {...props} orderEtag="order-new" /></TaskDragProvider>);
    const target = row('Первая');
    vi.spyOn(target, 'getBoundingClientRect').mockReturnValue({ top: 0, height: 40 } as DOMRect);
    const event = new MouseEvent('drop', { bubbles: true, cancelable: true, clientY: 0 });
    Object.defineProperty(event, 'dataTransfer', { value: dataTransfer });
    fireEvent(target, event);
    expect(onMove).toHaveBeenCalledWith(second, first, 'before', 'order-old');
    rendered.rerender(<TaskDragProvider disabled={false} onDrop={() => {}}><TaskList {...props} orderEtag={null} /></TaskDragProvider>);
    expect(row('Первая')).toHaveAttribute('draggable', 'false');
    fireEvent.keyDown(screen.getByRole('button', { name: 'Первая' }), { altKey: true, key: 'ArrowDown' });
    expect(onMove).toHaveBeenCalledTimes(1);
  });
  it('disables reordering in read-only projects while whole-row opening remains available', async () => {
    projectViews[0].availability = 'read_only'; taskViews = [task('Читать'), task('Ещё')];
    const user = userEvent.setup(); mount(); await user.click(await screen.findByRole('button', { name: 'Личное' })); await screen.findByRole('button', { name: 'Читать' });
    expect(row('Читать')).toHaveAttribute('draggable', 'false');
    fireEvent.keyDown(screen.getByRole('button', { name: 'Читать' }), { altKey: true, key: 'ArrowDown' });
    expect(api.reorderTask).not.toHaveBeenCalled();
    drop('Читать', 'Ещё');
    expect(api.reorderTask).not.toHaveBeenCalled();
    await user.click(row('Читать'));
    expect(screen.getByRole('heading', { name: 'Читать', level: 1 })).toBeVisible();
  });
});

describe('A76 category drag and drop', () => {
  const row = (title: string) => screen.getByRole('button', { name: title }).closest('li')!;
  function dragTo(title: string, target: Element) {
    const dataTransfer = { setData: vi.fn(), effectAllowed: '', dropEffect: '' };
    fireEvent.dragStart(row(title), { dataTransfer });
    fireEvent.dragOver(target, { dataTransfer });
    fireEvent.drop(target, { dataTransfer });
  }
  it('moves whole rows through empty and closed categories and preserves unrelated fields', async () => {
    const item = task('Перенос'); item.task.status = 'waiting'; item.task.outcome = 'Итог';
    item.task.planned_on = '2027-01-03'; item.task.due = { kind: 'date', date: '2027-01-04' };
    item.task.extensions = { custom: { keep: 7 }, 'ltt.inactive': false };
    taskViews = [item]; mount(); await ready();
    expect(row('Перенос')).toHaveAttribute('draggable', 'true');
    dragTo('Перенос', screen.getByRole('button', { name: 'Неактивные (0)' }));
    await waitFor(() => expect(taskViews[0].task.extensions['pts.inactive']).toBe(true));
    await userEvent.click(screen.getByRole('button', { name: 'Неактивные (1)' }));
    await screen.findByRole('button', { name: 'Перенос' });
    dragTo('Перенос', screen.getByRole('button', { name: 'Идеи (0)' }));
    await waitFor(() => expect(taskViews[0].task.extensions['pts.idea']).toBe(true));
    await userEvent.click(screen.getByRole('button', { name: 'Идеи (1)' }));
    await screen.findByRole('button', { name: 'Перенос' });
    dragTo('Перенос', screen.getByRole('button', { name: 'Нужно сделать (0)' }));
    await waitFor(() => expect(taskViews[0].task.extensions['pts.idea']).toBe(false));
    expect(taskViews[0].task).toEqual(expect.objectContaining({ status: 'waiting', outcome: 'Итог', planned_on: '2027-01-03', due: item.task.due, extensions: { custom: { keep: 7 }, 'ltt.inactive': false, 'pts.inactive': false, 'pts.idea': false } }));
    expect(api.reorderTask).not.toHaveBeenCalled();
  });
  it('blocks empty-outcome completion without any writes and hides its exact toast after one second', async () => {
    taskViews = [task('Без итога')]; mount(); await ready();
    vi.useFakeTimers();
    try {
      dragTo('Без итога', screen.getByRole('button', { name: 'Завершённые (0)' }));
      expect(screen.getByText('Для завершения задачи, заполните итог')).toBeVisible();
      expect(api.patchTask).not.toHaveBeenCalled(); expect(api.updateTask).not.toHaveBeenCalled(); expect(api.reorderTask).not.toHaveBeenCalled();
      await act(async () => { vi.advanceTimersByTime(999); });
      expect(screen.getByText('Для завершения задачи, заполните итог')).toBeVisible();
      await act(async () => { vi.advanceTimersByTime(1); });
      expect(screen.queryByText('Для завершения задачи, заполните итог')).not.toBeInTheDocument();
    } finally { vi.useRealTimers(); }
  });
  it.each(['done', 'canceled'] as const)('does not drag %s out of the chronologically sorted section', async status => {
    const item = task('Вернуть'); item.task.status = status; item.task.outcome = 'Сохранённый итог'; item.task.planned_on = '2027-01-03'; item.task.extensions = { custom: 8, 'pts.idea': true, 'ltt.inactive': false };
    taskViews = [item]; mount(); await ready();
    await userEvent.click(screen.getByRole('button', { name: 'Завершённые (1)' }));
    dragTo('Вернуть', screen.getByRole('button', { name: 'Неактивные (0)' }));
    expect(api.patchTask).not.toHaveBeenCalled();
    expect(taskViews[0].task.status).toBe(status);
    expect(taskViews[0].task.outcome).toBe('Сохранённый итог'); expect(taskViews[0].task.planned_on).toBe('2027-01-03');
  });
  it('completes with an outcome and refuses manual reordering between completed rows', async () => {
    const source = task('Готовая работа'), older = task('Старая'); source.task.outcome = 'Сделано'; older.task.status = 'done'; older.task.completed_at = '2026-01-01T00:00:00Z'; taskViews = [source, older];
    api.patchTask.mockImplementationOnce(async (view: TaskView, patch: TaskPatch) => {
      const completed = { ...view, task: { ...view.task, ...patch, completed_at: timestamp } } as TaskView;
      taskViews = taskViews.map(item => item.task.id === view.task.id ? completed : item);
      return structuredClone(completed);
    });
    mount(); await ready();
    dragTo('Готовая работа', screen.getByRole('button', { name: 'Завершённые (1)' }));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1));
    expect(api.patchTask.mock.calls[0][1]).toEqual({ status: 'done' });
    await userEvent.click(screen.getByRole('button', { name: 'Завершённые (2)' }));
    const list = await screen.findByRole('list', { name: 'Завершённые задачи' });
    expect(within(list).getAllByRole('listitem')[0]).toHaveTextContent('Готовая работа');
    dragTo('Старая', row('Готовая работа'));
    expect(api.reorderTask).not.toHaveBeenCalled(); expect(api.patchTask).toHaveBeenCalledTimes(1);
  });
  it('re-reads the order version after category change before placing relative to a target', async () => {
    const source = task('Активная'), target = task('Идея'); target.task.extensions['pts.idea'] = true; taskViews = [source, target];
    api.listTasks.mockImplementation(async () => ({ tasks: structuredClone(taskViews), diagnostics: [], next_cursor: null, order_etag: taskViews[0].task.extensions['pts.idea'] ? 'order-after-category' : 'order-before-category' }));
    mount(); await ready(); await userEvent.click(screen.getByRole('button', { name: 'Идеи (1)' }));
    dragTo('Активная', row('Идея'));
    await waitFor(() => expect(api.reorderTask).toHaveBeenCalledTimes(1));
    expect(api.reorderTask.mock.calls[0][0]).toEqual(expect.objectContaining({ task_id: source.task.id, target_task_id: target.task.id, expected_order_etag: 'order-after-category' }));
  });
  it('reports a failed second step and refreshes the category that was already saved', async () => {
    const source = task('Активная'), target = task('Идея'); target.task.extensions['pts.idea'] = true; taskViews = [source, target];
    api.reorderTask.mockRejectedValueOnce(apiError('CONFLICT', 'Порядок обновился извне'));
    mount(); await ready(); await userEvent.click(screen.getByRole('button', { name: 'Идеи (1)' }));
    dragTo('Активная', row('Идея'));
    expect(await screen.findByRole('alert')).toHaveTextContent('Категория изменена, но сохранить порядок не удалось. Порядок обновился извне');
    expect(taskViews[0].task.extensions['pts.idea']).toBe(true);
    expect(within(screen.getByRole('list', { name: 'Идеи' })).getByRole('button', { name: 'Активная' })).toBeVisible();
  });
  it('Ctrl+N immediately creates and opens the next generated title', async () => {
    taskViews = [task('Задача 4'), task('Обычная')]; mount(); await ready();
    fireEvent.keyDown(window, { key: 'n', ctrlKey: true });
    const input = await screen.findByRole('textbox', { name: 'Название' });
    expect(input).toHaveValue('Задача 5'); expect(input).toHaveFocus();
    expect(api.createTask).toHaveBeenCalledWith(personalId, 'Задача 5', expect.any(String));
  });
});

describe('A76 navigation during autosave', () => {
  it('waits for an in-flight save before Ctrl+N creates the next card', async () => {
    const item = task('Исходная'); taskViews = [item];
    let finish: () => void = () => {};
    api.patchTask.mockImplementationOnce((view: TaskView, patch: TaskPatch) => new Promise(resolve => {
      finish = () => {
        const saved = { ...view, etag: 'pending-saved', task: { ...view.task, ...patch } } as TaskView;
        taskViews = [saved]; resolve(saved);
      };
    }));
    const user = userEvent.setup(); mount(); await ready();
    await user.click(await screen.findByRole('button', { name: 'Исходная' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value: 'Сохраняется' } });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1), { timeout: 2200 });
    fireEvent.keyDown(window, { key: 'n', ctrlKey: true });
    expect(api.createTask).not.toHaveBeenCalled();
    await act(async () => { finish(); });
    await waitFor(() => expect(screen.getByRole('textbox', { name: 'Название' })).toHaveValue('Задача 1'));
    expect(api.createTask).toHaveBeenCalledTimes(1);
    expect(taskViews.find(view => view.task.id === item.task.id)?.task.description).toBe('Сохраняется');
  });
});


describe('A77 compact project task metadata', () => {
  it('places deletion at the end and a bordered user marker before the title without completion checkboxes', async () => {
    const dated = task('Полное название задачи, которое должно оставаться доступным после визуального сокращения');
    dated.task.planned_on = '2027-01-03'; dated.task.due = { kind: 'date', date: '2027-01-04' };
    dated.task.extensions['pts.requires_user'] = true;
    dated.task.extensions['pts.planned_dates'] = ['2027-01-03', '2099-01-02'];
    taskViews = [dated, task('Без дат')];
    const user = userEvent.setup(); mount(); await ready();
    const title = screen.getByRole('button', { name: dated.task.title });
    expect(title).toHaveAttribute('title', dated.task.title);
    expect(screen.queryByRole('button', { name: /Переместить задачу:/ })).not.toBeInTheDocument();
    const badge = within(title.closest('li')!).getByRole('img', { name: 'Для пользователя' });
    expect(badge.compareDocumentPosition(title) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(title.closest('li')!).queryByRole('checkbox')).not.toBeInTheDocument();
    expect(badge).toHaveAttribute('tabindex', '-1');
    expect(badge.textContent).toBe('');
    expect(title.querySelectorAll('[tabindex="0"]')).toHaveLength(0);
    const row = title.closest('li')!;
    const deletion = within(row).getByRole('button', { name: `Удалить задачу: ${dated.task.title}` });
    const plan = within(row).getByLabelText(/^План:/);
    const deadline = within(row).getByLabelText('Дедлайн: 2027-01-04');
    expect(deadline.compareDocumentPosition(deletion) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(row.lastElementChild).toBe(deletion);
    expect(plan.parentElement).toBe(deadline.parentElement);
    expect(plan.compareDocumentPosition(deadline) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(plan).toHaveTextContent('+1');
    expect(deadline).toHaveAttribute('datetime', '2027-01-04');
    const undatedRow = screen.getByRole('button', { name: 'Без дат' }).closest('li')!;
    expect(undatedRow.querySelector('time')).toBeNull();
    expect(undatedRow.lastElementChild).toBe(within(undatedRow).getByRole('button', { name: 'Удалить задачу: Без дат' }));
    await user.hover(badge);
    expect(await screen.findByRole('tooltip')).toHaveTextContent('Для пользователя');
  });
  it('keeps the card number visible while autosave refreshes project pages', async () => {
    const first = task('Стабильный номер'); taskViews = [first, task('Другая задача')];
    const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Стабильный номер' }));
    expect(screen.getByLabelText('Номер задачи: 1')).toHaveTextContent('№1');
    let finish!: (value: { tasks: TaskView[]; diagnostics: never[]; next_cursor: null; order_etag: string }) => void;
    api.listTasks.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value: 'Сохраняется' } });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(1), { timeout: 2000 });
    await waitFor(() => expect(finish).toBeTypeOf('function'));
    expect(screen.getByLabelText('Номер задачи: 1')).toHaveTextContent('№1');
    await act(async () => finish({ tasks: structuredClone(taskViews), diagnostics: [], next_cursor: null, order_etag: 'fresh-order' }));
    expect(screen.getByLabelText('Номер задачи: 1')).toHaveTextContent('№1');
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Сохраняется');
  });
  it('shows an exact deadline in its stored timezone and omits the missing plan', async () => {
    const dated = task('Точный дедлайн');
    dated.task.due = { kind: 'datetime', at: '2027-01-04T01:00:00Z', timezone: 'America/Los_Angeles' };
    taskViews = [dated]; mount(); await ready();
    const row = screen.getByRole('button', { name: 'Точный дедлайн' }).closest('li')!;
    expect(within(row).getByLabelText('Дедлайн: 03.01.2027')).toHaveTextContent('03.01.2027');
    expect(row.querySelectorAll('time')).toHaveLength(1);
    expect(within(row).queryByLabelText(/^План:/)).not.toBeInTheDocument();
  });
  it('groups the card date controls before category and parent below the user checkbox', async () => {
    taskViews = [task('Карточка')]; const user = userEvent.setup(); mount(); await ready();
    await user.click(screen.getByRole('button', { name: 'Карточка' }));
    const planGroup = screen.getByLabelText('Плановая дата').closest('[class*="taskDeadline"]')!.parentElement!;
    const categoryGroup = screen.getByLabelText('Категория задачи').closest<HTMLElement>('[class*="cardProperties"]')!;
    expect(within(planGroup).getByLabelText('Дедлайн')).toBeVisible();
    expect(within(categoryGroup).getByLabelText('Родительская задача')).toBeVisible();
    expect(planGroup.compareDocumentPosition(categoryGroup) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const userFlag = within(planGroup).getByRole('checkbox', { name: 'Задача для пользователя' });
    const agentFlag = within(planGroup).getByRole('checkbox', { name: 'Задача от агента' });
    expect(userFlag.compareDocumentPosition(agentFlag) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(agentFlag.compareDocumentPosition(screen.getByLabelText('Плановая дата')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});
