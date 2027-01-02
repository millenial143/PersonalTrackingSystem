import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { Tracker, createQueryClient } from '../../../apps/desktop/src/App';
import { ProjectTree } from '../../../apps/desktop/src/ProjectTree';
import { ProjectDropButton } from '../../../apps/desktop/src/ProjectDropButton';
import { ProjectActionSettings } from '../../../apps/desktop/src/ProjectActionSettings';
import type { ProjectDropEvent, ProjectView, TaskView } from '../../../apps/desktop/src/bridge';
import type { TaskPatch } from '../../../apps/desktop/src/contracts';

const api = vi.hoisted(() => ({ bootstrap: vi.fn(), getDashboard: vi.fn(), listTasks: vi.fn(), getTask: vi.fn(), connectProject: vi.fn(), listenProjectDrop: vi.fn(), openProjectFolder: vi.fn(), getInstructionsStatus: vi.fn(), patchTask: vi.fn(), runProjectTerminalAction: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));
let receive: (event: ProjectDropEvent) => void;
const stop = vi.fn();
const personal = '25a206c4-df43-4901-943e-aeb909c1dc6e';
const id = '79b85c73-2137-4550-9da2-e1b3e87d56fc';
function project(project_id: string, name: string, path = `/tmp/${name}`): ProjectView {
  return { project_id, name, canonical_path: path, availability: 'available', etag: 'etag', diagnostics: [], project: null };
}
function bounds() {
  vi.spyOn(screen.getByRole('button', { name: 'Подключить пространство' }), 'getBoundingClientRect').mockReturnValue({ left: 10, right: 210, top: 100, bottom: 140, x: 10, y: 100, width: 200, height: 40, toJSON: () => ({}) });
}
beforeEach(() => {
  vi.resetAllMocks();
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  api.listenProjectDrop.mockImplementation(async handler => { receive = handler; return stop; });
  api.bootstrap.mockResolvedValue({ projects: [project(personal, 'Личное', '')], personal_project_id: personal });
  api.getDashboard.mockResolvedValue({ sections: [], total: 0, partial: false, diagnostics: [], next_cursor: null });
  api.listTasks.mockResolvedValue({ tasks: [], diagnostics: [], next_cursor: null, order_etag: 'order' });
  api.getInstructionsStatus.mockResolvedValue({ status: 'missing' });
});

describe('Project context menu', () => {
  it('runs only explicitly selected saved actions in the context folder', async () => {
    const values = new Map<string, string>();
    Object.defineProperty(window, 'localStorage', { configurable: true, value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    } });
    api.bootstrap.mockResolvedValue({ projects: [project(personal, 'Личное', ''), project(id, 'Project')], personal_project_id: personal });
    render(<QueryClientProvider client={createQueryClient()}><Tracker /><ProjectActionSettings disabled={false} /></QueryClientProvider>);
    fireEvent.change(screen.getByLabelText('Название действия'), { target: { value: 'Открыть Codex CLI' } });
    fireEvent.change(screen.getByLabelText('Команда'), { target: { value: 'codex_proxy' } });
    fireEvent.click(screen.getByLabelText('Оставлять терминал открытым после выполнения'));
    fireEvent.click(screen.getByRole('button', { name: 'Добавить действие' }));
    expect(api.runProjectTerminalAction).not.toHaveBeenCalled();
    fireEvent.contextMenu(await screen.findByRole('button', { name: 'Личное' }));
    expect(screen.getByRole('menuitem', { name: 'Открыть Codex CLI' })).toBeDisabled();
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Project' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Открыть Codex CLI' }));
    expect(api.runProjectTerminalAction).toHaveBeenCalledExactlyOnceWith(id, 'codex_proxy', true);
    await userEvent.click(screen.getByRole('button', { name: 'Удалить Открыть Codex CLI' }));
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Project' }));
    expect(screen.queryByRole('menuitem', { name: 'Открыть Codex CLI' })).not.toBeInTheDocument();
  });
  it('opens a terminal in the context project and navigates both compact menu actions', async () => {
    const select = vi.fn(), terminal = vi.fn();
    render(<ProjectTree projects={[project(id, 'Project'), project(personal, 'Личное', '')]} personalId={personal} selectedId={personal} disabled={false} onSelect={select} onOpenFolder={vi.fn()} onOpenTerminal={terminal} />);
    const trigger = screen.getByRole('button', { name: 'Project' });
    fireEvent.contextMenu(trigger);
    const folder = screen.getByRole('menuitem', { name: 'Открыть в файловом менеджере' });
    const item = screen.getByRole('menuitem', { name: 'Открыть терминал здесь' });
    expect(folder).toHaveFocus();
    fireEvent.keyDown(folder, { key: 'ArrowDown' }); expect(item).toHaveFocus();
    await userEvent.click(item);
    expect(terminal).toHaveBeenCalledExactlyOnceWith(id);
    expect(select).not.toHaveBeenCalled(); expect(trigger).toHaveFocus();
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Личное' }));
    expect(screen.getByRole('menuitem', { name: 'Открыть терминал здесь' })).toBeDisabled();
  });
  it('opens the target project without selecting it and supports keyboard focus/Escape', async () => {
    const select = vi.fn(), open = vi.fn();
    render(<ProjectTree projects={[project(id, 'Project'), project(personal, 'Личное', '')]} personalId={personal} selectedId={personal} disabled={false} onSelect={select} onOpenFolder={open} />);
    const trigger = screen.getByRole('button', { name: 'Project' });
    fireEvent.contextMenu(trigger, { clientX: 300, clientY: 200 });
    const item = screen.getByRole('menuitem', { name: 'Открыть в файловом менеджере' });
    expect(item).toHaveFocus();
    await userEvent.click(item);
    expect(open).toHaveBeenCalledWith(id); expect(select).not.toHaveBeenCalled();
    fireEvent.keyDown(trigger, { key: 'F10', shiftKey: true });
    expect(screen.getByRole('menuitem', { name: 'Открыть в файловом менеджере' })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole('menuitem', { name: 'Открыть в файловом менеджере' }), { key: 'Escape' });
    expect(screen.queryByRole('menu')).not.toBeInTheDocument(); expect(trigger).toHaveFocus();
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Личное' }));
    expect(screen.getByRole('menuitem', { name: 'Открыть в файловом менеджере' })).toBeDisabled();
  });
});

describe('Native folder drop target', () => {
  it('accepts one native path only inside the button and preserves logical GTK coordinates at scale 2', async () => {
    const drop = vi.fn(), error = vi.fn();
    Object.defineProperty(window, 'devicePixelRatio', { configurable: true, value: 2 });
    const mounted = render(<ProjectDropButton disabled={false} onClick={vi.fn()} onDrop={drop} onError={error} />); bounds();
    await waitFor(() => expect(api.listenProjectDrop).toHaveBeenCalledOnce());
    act(() => receive({ type: 'drop', x: 220, y: 110, paths: ['/tmp/outside'] }));
    expect(drop).not.toHaveBeenCalled();
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/Папка с пробелами'] }));
    expect(drop).toHaveBeenCalledExactlyOnceWith('/tmp/Папка с пробелами');
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/a', '/tmp/b'] }));
    expect(error.mock.calls[0][0].message).toContain('одну папку');
    // Internal task drag has no native filesystem paths and cannot connect a project.
    fireEvent.drop(screen.getByRole('button'), { dataTransfer: { files: [], types: ['application/x-pts-task'] } });
    expect(drop).toHaveBeenCalledTimes(1);
    mounted.unmount(); expect(stop).toHaveBeenCalledOnce();
  });
  it('ignores a drop when disabled or while any modal is open', async () => {
    const drop = vi.fn();
    const rendered = render(<ProjectDropButton disabled onClick={vi.fn()} onDrop={drop} onError={vi.fn()} />); bounds();
    await waitFor(() => expect(api.listenProjectDrop).toHaveBeenCalledOnce());
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/project'] }));
    rendered.rerender(<><ProjectDropButton disabled={false} onClick={vi.fn()} onDrop={drop} onError={vi.fn()} /><div role="dialog" /></>);
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/project'] }));
    expect(drop).not.toHaveBeenCalled();
  });
  it('saves the card before native connection, preserves its data and retries the same failed operation', async () => {
    const connected = project(id, 'Dropped project');
    let view: TaskView = { task: { id: crypto.randomUUID(), project_id: personal, schema_version: 2, parent_task_id: null, title: 'Открытая задача', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: '2026-12-09T10:00:00Z', updated_at: '2026-12-09T10:00:00Z', completed_at: null, deleted_at: null, revision: 1, extensions: { custom: 9 } }, etag: 'etag', availability: 'available', committed: true, index_pending: false };
    api.getTask.mockImplementation(async () => structuredClone(view));
    api.listTasks.mockImplementation(async () => ({ tasks: [structuredClone(view)], diagnostics: [], next_cursor: null, order_etag: 'order' }));
    api.patchTask.mockImplementation(async (_view: TaskView, patch: TaskPatch) => { view = { ...view, etag: 'saved', task: { ...view.task, ...patch } } as TaskView; return structuredClone(view); });
    api.connectProject.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Не получен ответ', field_errors: {}, retryable: true });
    api.connectProject.mockImplementationOnce(async () => { api.bootstrap.mockResolvedValue({ projects: [project(personal, 'Личное', ''), connected], personal_project_id: personal }); return connected; });
    render(<QueryClientProvider client={createQueryClient()}><Tracker /></QueryClientProvider>);
    await userEvent.click(await screen.findByRole('button', { name: 'Личное' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Открытая задача' }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Описание' }), 'Мой черновик');
    bounds();
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/Dropped project'] }));
    await screen.findByText('Не получен ответ');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(api.patchTask.mock.calls[0][1]).toEqual({ description: 'Мой черновик' });
    expect(api.patchTask.mock.invocationCallOrder[0]).toBeLessThan(api.connectProject.mock.invocationCallOrder[0]);
    expect(view.task.description).toBe('Мой черновик'); expect(view.task.extensions).toEqual({ custom: 9 });
    const requestId = api.connectProject.mock.calls[0][1];
    await waitFor(() => expect(screen.getByRole('button', { name: 'Подключить пространство' })).toBeEnabled());
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/Dropped project'] }));
    await screen.findByRole('heading', { name: 'Dropped project' });
    expect(api.connectProject.mock.calls[1]).toEqual(['/tmp/Dropped project', requestId]);
    await userEvent.click(screen.getByRole('button', { name: 'Личное' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Открытая задача' }));
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Мой черновик');
    expect(api.patchTask).toHaveBeenCalledTimes(1);
  });
  it('does not connect or discard a card draft if the required save fails', async () => {
    const view: TaskView = { task: { id: crypto.randomUUID(), project_id: personal, schema_version: 2, parent_task_id: null, title: 'Открытая задача', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: '2026-12-09T10:00:00Z', updated_at: '2026-12-09T10:00:00Z', completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'etag', availability: 'available', committed: false, index_pending: false };
    api.getTask.mockResolvedValue(view);
    api.patchTask.mockRejectedValue({ code: 'IO_ERROR', message: 'Не удалось сохранить черновик', field_errors: {}, retryable: true });
    api.listTasks.mockResolvedValue({ tasks: [view], diagnostics: [], next_cursor: null, order_etag: 'order' });
    render(<QueryClientProvider client={createQueryClient()}><Tracker /></QueryClientProvider>);
    await userEvent.click(await screen.findByRole('button', { name: 'Личное' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Открытая задача' }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Описание' }), 'Не потерять этот текст');
    bounds();
    act(() => receive({ type: 'drop', x: 110, y: 120, paths: ['/tmp/new'] }));
    await screen.findByText('Не удалось сохранить черновик');
    expect(api.connectProject).not.toHaveBeenCalled();
    expect(view.task.description).toBe('');
    expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveValue('Не потерять этот текст');
    expect(api.connectProject).not.toHaveBeenCalled();
  });
});
