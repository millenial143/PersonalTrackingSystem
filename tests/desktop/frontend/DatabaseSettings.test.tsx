import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import type { DatabaseInfo, ProjectView, TaskView, TaskPatch } from '../../../apps/desktop/src/contracts';
import { Tracker, createQueryClient } from '../../../apps/desktop/src/App';
import { DatabaseSettings, DatabaseWorkspace } from '../../../apps/desktop/src/DatabaseSettings';
import { previewTestBook, testBook, testGlobal } from './instructionTestFixtures';

const api = vi.hoisted(() => ({ getDatabase: vi.fn(), adoptDatabaseContext: vi.fn(), chooseDatabaseFile: vi.fn(), changeDatabase: vi.fn(), getInstructions: vi.fn(), previewInstructions: vi.fn(), listenProjectActivation: vi.fn(), claimProjectActivation: vi.fn(), bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), getTask: vi.fn(), patchTask: vi.fn(), createTask: vi.fn(), syncRequest: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));
const db = (id: string): DatabaseInfo => ({ database_id: id, path: `/tmp/${id}.sqlite3`, schema_version: 1, context: `context-${id}`, available: true, message: null });
const a = db('a'); const b = db('b');
const stamp = '2026-12-01T10:00:00Z';
const personalId = 'c0d45116-cba7-4a46-903e-5a6bf80661f4';
const project: ProjectView = { project_id: personalId, name: 'Личное', canonical_path: '/tmp/personal', availability: 'available', etag: 'project', diagnostics: [], project: { schema_version: 1, id: personalId, name: 'Личное', description: '', created_at: stamp, updated_at: stamp, archived_at: null, revision: 1 } };
function task(title: string): TaskView { return { task: { schema_version: 2, id: '18a3408b-1e4b-4828-af8a-d3a6e8cd3f30', project_id: personalId, parent_task_id: null, title, description: '', outcome: '', status: 'doing', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'task', availability: 'available', committed: true, index_pending: false }; }
let active: DatabaseInfo; let stored: TaskView; let createdTasks: TaskView[];
function mountWorkspace() {
  const client = createQueryClient();
  const ui = render(<QueryClientProvider client={client}><DatabaseWorkspace>{session => <Tracker key={session.database.context} databaseSession={session} />}</DatabaseWorkspace></QueryClientProvider>);
  return { ...ui, client };
}
beforeEach(() => {
  vi.resetAllMocks(); vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  active = a; stored = task('Задача базы A'); createdTasks = [];
  api.getDatabase.mockImplementation(async () => active);
  api.bootstrap.mockResolvedValue({ projects: [project], personal_project_id: personalId });
  api.getDashboard.mockImplementation(async () => ({ sections: [{ key: 'doing', tasks: [structuredClone(stored)], count: 1 }], total: 1, partial: false, diagnostics: [], next_cursor: null }));
  api.listTasks.mockImplementation(async () => ({ tasks: structuredClone([stored, ...createdTasks]), diagnostics: [], next_cursor: null, order_etag: 'order' }));
  api.getTask.mockImplementation(async (_projectId: string, taskId: string) => structuredClone([stored, ...createdTasks].find(view => view.task.id === taskId) ?? stored));
  api.createTask.mockImplementation(async (_projectId: string, title: string) => {
    const created = task(title); created.task.id = crypto.randomUUID(); createdTasks.push(created); return structuredClone(created);
  });
  api.patchTask.mockImplementation(async (view: TaskView, patch: TaskPatch) => {
    const saved = { ...view, etag: 'saved', task: { ...view.task, ...patch, revision: view.task.revision + 1 } } as TaskView;
    if (stored.task.id === view.task.id) stored = saved;
    else createdTasks = createdTasks.map(item => item.task.id === view.task.id ? saved : item);
    return structuredClone(saved);
  });
  api.getInstructions.mockResolvedValue(testGlobal());
  api.previewInstructions.mockResolvedValue(previewTestBook(testBook));
  api.listenProjectActivation.mockResolvedValue(vi.fn());
  api.claimProjectActivation.mockResolvedValue(null);
  api.syncRequest.mockImplementation(async method => {
    if (method === 'get') return { origin: 'https://example.test', has_token: true, ca_pem: '', server_id: null, diary_folder: '', allow_loopback_http: false };
    if (method === 'conflicts') return { records: [], files: [], archive: [] };
    if (method === 'restore') throw new Error('Восстановление не удалось');
    return { skipped: true };
  });
  api.chooseDatabaseFile.mockResolvedValue('/tmp/b.sqlite3');
  api.changeDatabase.mockImplementation(async mode => { if (mode !== 'export') { active = b; stored = task('Задача базы B'); } return b; });
});

describe('portable database workspace', () => {
  it('switches database after a native picker and discards all old workspace caches and local drafts', async () => {
    const user = userEvent.setup(); const ui = mountWorkspace(); await screen.findByRole('button', { name: 'Задача базы A' });
    ui.client.setQueryData(['task', 'unrelated-old-cache'], { title: 'old' });
    await user.click(screen.getByRole('button', { name: 'Настройки приложения' }));
    await user.click(screen.getByRole('button', { name: 'Открыть базу…' }));
    await screen.findByRole('button', { name: 'Задача базы B' });
    expect(api.chooseDatabaseFile).toHaveBeenCalledWith('open');
    expect(api.changeDatabase).toHaveBeenCalledWith('open', '/tmp/b.sqlite3', expect.any(String));
    expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-b');
    expect(ui.client.getQueryData(['task', 'unrelated-old-cache'])).toBeUndefined();
    expect(screen.queryByRole('button', { name: 'Задача базы A' })).not.toBeInTheDocument();
  });

  it('saves the task card before switching and leaves the old workspace intact when switching fails', async () => {
    api.changeDatabase.mockRejectedValueOnce({ code: 'UNSUPPORTED_SCHEMA', message: 'Неизвестный формат базы', retryable: false, field_errors: {}, current: null, request_id: null });
    const user = userEvent.setup(); const ui = mountWorkspace(); await user.click(await screen.findByRole('button', { name: 'Задача базы A' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Сохранить в базе A');
    ui.client.setQueryData(['task', 'old-cache'], { keep: true });
    await user.click(screen.getByRole('button', { name: 'Настройки приложения' }));
    await user.click(screen.getByRole('button', { name: 'Открыть базу…' }));
    await screen.findByText('Неизвестный формат базы');
    expect(api.patchTask).toHaveBeenCalledWith(expect.objectContaining({ task: expect.objectContaining({ id: stored.task.id }) }), { description: 'Сохранить в базе A' }, expect.any(String));
    expect(api.patchTask.mock.invocationCallOrder[0]).toBeLessThan(api.changeDatabase.mock.invocationCallOrder[0]);
    expect(active.context).toBe('context-a'); expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-a');
    expect(ui.client.getQueryData(['task', 'old-cache'])).toEqual({ keep: true });
    await user.click(screen.getByRole('button', { name: 'Закрыть настройки приложения' }));
    expect(screen.getByRole('heading', { name: 'Задача базы A', level: 1 })).toBeVisible();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Сохранить в базе A');
    expect(stored.task.description).toBe('Сохранить в базе A');
  });

  it('keeps the card draft and old database when saving before a switch fails', async () => {
    api.patchTask.mockRejectedValue({ code: 'IO_ERROR', message: 'Сохранение недоступно', retryable: true, field_errors: {} });
    const user = userEvent.setup(); mountWorkspace(); await user.click(await screen.findByRole('button', { name: 'Задача базы A' }));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Не потерять');
    await user.click(screen.getByRole('button', { name: 'Настройки приложения' }));
    await user.click(screen.getByRole('button', { name: 'Открыть базу…' }));
    await screen.findByText('Сохранение недоступно');
    expect(api.changeDatabase).not.toHaveBeenCalled(); expect(active.context).toBe('context-a');
    expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-a');
    await user.click(screen.getByRole('button', { name: 'Закрыть настройки приложения' }));
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Не потерять'); expect(stored.task.description).toBe('');
  });

  it('does not silently adopt an external switch or discard the current card draft', async () => {
    const user = userEvent.setup(); mountWorkspace(); await user.click(await screen.findByRole('button', { name: 'Задача базы A' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value: 'Мой черновик' } });
    active = b; fireEvent(window, new Event('focus'));
    await screen.findByText('В другом окне выбрана другая база');
    const writesBefore = api.patchTask.mock.calls.length;
    expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-a');
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Мой черновик');
    expect(screen.getByRole('textbox', { name: 'Описание' })).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Сохранить изменения' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Открыть выбранную базу в этом окне' }));
    await new Promise(resolve => setTimeout(resolve, 1100));
    expect(api.patchTask).toHaveBeenCalledTimes(writesBefore); expect(api.changeDatabase).not.toHaveBeenCalled();
    expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-a');
    expect(screen.getByRole('heading', { name: 'Задача базы A', level: 1 })).toBeVisible();
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Мой черновик');
    expect(stored.task.description).toBe('');
  });

  it('offers create/open recovery for a missing selected file and uses its locator context', async () => {
    active = { ...a, available: false, message: 'Файл отсутствует' };
    const user = userEvent.setup(); mountWorkspace(); await screen.findByText('Файл отсутствует');
    expect(screen.getByRole('button', { name: 'Сохранить копию…' })).toBeDisabled();
    expect(api.bootstrap).not.toHaveBeenCalled();
    expect(api.adoptDatabaseContext).toHaveBeenCalledWith('context-a');
    await user.click(screen.getByRole('button', { name: 'Создать базу…' }));
    await screen.findByRole('button', { name: 'Задача базы B' });
    expect(api.changeDatabase).toHaveBeenCalledWith('create', '/tmp/b.sqlite3', expect.any(String));
  });

  it('opens a saved generated card by button and keeps export in the existing database', async () => {
    const original = structuredClone(stored);
    const user = userEvent.setup(); mountWorkspace(); await screen.findByRole('button', { name: 'Задача базы A' });
    expect(screen.queryByRole('textbox', { name: 'Название задачи' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Добавить в Личное' }));
    expect(await screen.findByRole('textbox', { name: 'Название' })).toHaveValue('Задача 1');
    expect(api.createTask).toHaveBeenCalledWith(personalId, 'Задача 1', expect.any(String));
    await user.type(screen.getByRole('textbox', { name: 'Описание' }), 'Описание новой задачи');
    await user.click(screen.getByRole('button', { name: 'Настройки приложения' }));
    await user.click(screen.getByRole('button', { name: 'Сохранить копию…' }));
    await screen.findByText(/Копия сохранена/);
    expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-a'); expect(active.context).toBe('context-a');
    expect(api.changeDatabase).toHaveBeenCalledExactlyOnceWith('export', '/tmp/b.sqlite3', expect.any(String));
    await user.click(screen.getByRole('button', { name: 'Закрыть настройки приложения' }));
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Описание новой задачи');
    await waitFor(() => expect(createdTasks[0].task.description).toBe('Описание новой задачи'), { timeout: 2200 });
    expect(stored).toEqual(original); expect(createdTasks[0].task.project_id).toBe(personalId);
  });

  it('reuses the request ID after a lost export response and ignores a cancelled picker', async () => {
    const user = userEvent.setup(); const changed = vi.fn();
    api.changeDatabase.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Ответ потерян', retryable: true });
    const client = createQueryClient(); render(<QueryClientProvider client={client}><DatabaseSettings database={a} onChanged={changed} beforeSwitch={action => action()} /></QueryClientProvider>);
    await user.click(screen.getByRole('button', { name: 'Сохранить копию…' })); await screen.findByText('Ответ потерян');
    await user.click(screen.getByRole('button', { name: 'Повторить операцию' })); await screen.findByText(/Копия сохранена/);
    expect(api.changeDatabase.mock.calls[0][2]).toBe(api.changeDatabase.mock.calls[1][2]); expect(changed).not.toHaveBeenCalled();
    api.chooseDatabaseFile.mockResolvedValueOnce(null); await user.click(screen.getByRole('button', { name: 'Открыть базу…' }));
    await waitFor(() => expect(api.chooseDatabaseFile).toHaveBeenCalledTimes(2)); expect(api.changeDatabase).toHaveBeenCalledTimes(2);
  });

  it('retains the request ID if switching committed but the verification response was lost', async () => {
    const user = userEvent.setup(); const changed = vi.fn().mockResolvedValue(undefined);
    api.getDatabase.mockRejectedValueOnce(new Error('Не получен ответ о выбранной базе')).mockResolvedValue(b);
    render(<QueryClientProvider client={createQueryClient()}><DatabaseSettings database={a} onChanged={changed} beforeSwitch={action => action()} /></QueryClientProvider>);
    await user.click(screen.getByRole('button', { name: 'Создать базу…' })); await screen.findByText('Не получен ответ о выбранной базе');
    expect(changed).not.toHaveBeenCalled(); expect(screen.queryByText('Выбор базы не изменён.')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Повторить операцию' })); await waitFor(() => expect(changed).toHaveBeenCalledWith(b));
    expect(api.changeDatabase.mock.calls[0][2]).toBe(api.changeDatabase.mock.calls[1][2]);
  });

  it('does not adopt a historical replay result if another database is now selected', async () => {
    const user = userEvent.setup(); const changed = vi.fn();
    api.getDatabase.mockResolvedValue(db('c'));
    render(<QueryClientProvider client={createQueryClient()}><DatabaseSettings database={a} onChanged={changed} beforeSwitch={action => action()} /></QueryClientProvider>);
    await user.click(screen.getByRole('button', { name: 'Открыть базу…' })); await screen.findByText(/Операция завершена, но в другом окне/);
    expect(changed).not.toHaveBeenCalled(); expect(screen.queryByRole('button', { name: 'Повторить операцию' })).not.toBeInTheDocument();
  });
});

describe('application settings sections', () => {
  async function openSettings(user: ReturnType<typeof userEvent.setup>) {
    mountWorkspace();
    await user.click(await screen.findByRole('button', { name: 'Настройки приложения' }));
  }
  function section(name: string) { return screen.getByRole('tab', { name }); }
  function quantity() { return screen.getByRole('spinbutton', { name: 'Задачи в обзоре' }); }
  async function enterDrafts(user: ReturnType<typeof userEvent.setup>) {
    await user.click(section('Интерфейс'));
    fireEvent.change(quantity(), { target: { value: '81' } });
    await user.click(section('Инструкции'));
    await user.click(await screen.findByRole('checkbox', { name: 'Проект и трекер' }));
  }
  async function expectDrafts(user: ReturnType<typeof userEvent.setup>) {
    expect(section('Интерфейс')).toHaveAccessibleDescription(/несохранённые изменения/i);
    expect(section('Инструкции')).toHaveAccessibleDescription(/несохранённые изменения/i);
    await user.click(section('Интерфейс'));
    expect(quantity()).toHaveValue(81);
    await user.click(section('Инструкции'));
    expect(screen.getByRole('checkbox', { name: 'Проект и трекер' })).not.toBeChecked();
  }

  it('navigates directly focused horizontal sections with arrow keys and hides inactive controls', async () => {
    const user = userEvent.setup(); await openSettings(user);
    const tabs = screen.getByRole('tablist');
    expect(within(tabs).getAllByRole('tab')).toHaveLength(4);
    expect(section('Данные')).toHaveAttribute('aria-selected', 'true');
    expect(screen.queryByRole('spinbutton', { name: 'Задачи в обзоре' })).not.toBeInTheDocument();
    section('Данные').focus();
    await user.keyboard('{ArrowRight}');
    expect(section('Синхронизация')).toHaveFocus();
    expect(section('Синхронизация')).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tabpanel', { name: 'Синхронизация' })).toBeVisible();
    await user.keyboard('{End}');
    expect(section('Инструкции')).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(section('Инструкции')).toHaveFocus();
    await user.keyboard('{Home}{ArrowLeft}');
    expect(section('Инструкции')).toHaveFocus();
    await user.keyboard('{Home}');
    expect(section('Данные')).toHaveFocus();
    expect(within(tabs).getAllByRole('tab').every(tab => tab.tabIndex === -1)).toBe(true);
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Настройки приложения' })).toHaveFocus();
  });

  it('keeps interface and instruction drafts across sections and after a confirmed database switch fails', async () => {
    const user = userEvent.setup(); await openSettings(user);
    await enterDrafts(user);
    await expectDrafts(user);
    await user.click(section('Данные'));
    await user.click(screen.getByRole('button', { name: 'Сохранить копию…' }));
    expect(await screen.findByText(/Копия сохранена/)).toBeVisible();
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();

    api.changeDatabase.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Не удалось переключить базу', retryable: false });
    await user.click(screen.getByRole('button', { name: 'Открыть базу…' }));
    await user.click(await screen.findByRole('button', { name: 'Продолжить без сохранения' }));
    expect(await screen.findByText('Не удалось переключить базу')).toBeVisible();
    expect(api.adoptDatabaseContext).toHaveBeenLastCalledWith('context-a');
    await user.click(screen.getByRole('button', { name: 'Закрыть настройки приложения' }));
    await user.click(await screen.findByRole('button', { name: 'Остаться' }));
    await expectDrafts(user);
  });

  it('continues guarding both drafts after a cancelled restore picker or a failed restore', async () => {
    const user = userEvent.setup(); await openSettings(user);
    await enterDrafts(user);
    await user.click(section('Синхронизация'));
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));

    api.chooseDatabaseFile.mockResolvedValueOnce(null);
    await user.click(await screen.findByRole('button', { name: 'Создать базу с сервера…' }));
    await user.click(await screen.findByRole('button', { name: 'Продолжить без сохранения' }));
    await waitFor(() => expect(api.chooseDatabaseFile).toHaveBeenCalledWith('create'));
    expect(api.syncRequest).not.toHaveBeenCalledWith('restore', expect.anything());
    await expectDrafts(user);

    await user.click(section('Синхронизация'));
    await user.click(screen.getByRole('button', { name: 'Создать базу с сервера…' }));
    await user.click(await screen.findByRole('button', { name: 'Продолжить без сохранения' }));
    expect(await screen.findByText('Восстановление не удалось')).toBeVisible();
    await user.keyboard('{Escape}');
    await user.click(await screen.findByRole('button', { name: 'Остаться' }));
    await expectDrafts(user);
    expect(api.changeDatabase).not.toHaveBeenCalled();
  });

  it('does not keep discarded settings or their dirty badges after closing and reopening', async () => {
    const user = userEvent.setup(); await openSettings(user);
    await enterDrafts(user);
    await user.keyboard('{Escape}');
    await user.click(await screen.findByRole('button', { name: 'Продолжить без сохранения' }));
    await user.click(screen.getByRole('button', { name: 'Настройки приложения' }));
    expect(section('Интерфейс')).not.toHaveAccessibleDescription();
    expect(section('Инструкции')).not.toHaveAccessibleDescription();
    await user.click(section('Интерфейс'));
    expect(quantity()).not.toHaveValue(81);
  });
});
