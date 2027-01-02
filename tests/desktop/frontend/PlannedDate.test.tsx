import { createRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ApiError, TaskView } from '../../../apps/desktop/src/bridge';
import type { TaskPatch } from '../../../apps/desktop/src/contracts';
import { TaskCard, type TaskCardHandle } from '../../../apps/desktop/src/TaskCard';

const api = vi.hoisted(() => ({ getTask: vi.fn(), patchTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const stamp = '2026-12-01T10:00:00Z';
function fixture(): TaskView {
  return { task: { schema_version: 2, id: '8066db64-dfb4-40e1-9af0-1436aa7518fb', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Планировать подготовку', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: { kind: 'date', date: '2026-12-10' }, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: null, deleted_at: null, revision: 1, extensions: {} }, etag: 'initial', availability: 'available', committed: true, index_pending: false };
}
let stored: TaskView;
function mount(options: { canWrite?: boolean; timezone?: string; backLabel?: string } = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const navigationRef = createRef<TaskCardHandle>();
  const onNavigate = vi.fn();
  const ui = render(<QueryClientProvider client={client}><TaskCard view={structuredClone(stored)} views={[structuredClone(stored)]} canWrite={options.canWrite ?? true} hasMore={false} loadingMore={false} loadMore={() => {}} onNavigate={onNavigate} navigationRef={navigationRef} projectName="Проект" timezone={options.timezone ?? 'Asia/Yekaterinburg'} backLabel={options.backLabel} /></QueryClientProvider>);
  return { ...ui, client, onNavigate };
}
const planned = () => screen.getByLabelText('Плановая дата');
function selectPlan(day: string) {
  fireEvent.click(planned());
  const previous = screen.queryByRole('button', { pressed: true });
  if (previous) fireEvent.click(previous);
  fireEvent.click(screen.getByRole('button', { name: day }));
  fireEvent.keyDown(document, { key: 'Escape' });
}
const save = () => fireEvent.keyDown(screen.getByRole('textbox', { name: 'Описание' }), { key: 'Enter', ctrlKey: true });
async function saved(count: number) { await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(count)); await waitFor(() => expect(screen.getByRole('status')).not.toHaveTextContent('Сохраняем…')); }
afterEach(() => vi.useRealTimers());
beforeEach(() => {
  vi.resetAllMocks();
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(new Date('2026-12-01T10:00:00Z'));
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  stored = fixture();
  api.getTask.mockImplementation(async () => structuredClone(stored));
  api.patchTask.mockImplementation(async (view: TaskView, patch: TaskPatch) => {
    stored = { ...view, etag: `${view.etag}-saved`, task: { ...view.task, ...patch, revision: view.task.revision + 1 } } as TaskView;
    return structuredClone(stored);
  });
});

describe('planned date in task card', () => {
  it('adds, changes and clears planning independently of the deadline, retaining it after reopening', async () => {
    const user = userEvent.setup(); const ui = mount();
    const invalidate = vi.spyOn(ui.client, 'invalidateQueries');
    await waitFor(() => expect(api.getTask).toHaveBeenCalled());
    selectPlan('05.12.2026');
    save(); await saved(1);
    expect(api.patchTask.mock.calls[0][1]).toEqual({ planned_on: '2026-12-05' });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ['dashboard'] });
    ui.unmount(); mount();
    expect(planned()).toHaveTextContent('05.12.2026');
    expect(screen.getByLabelText('Дедлайн')).toHaveTextContent('10.12.2026');
    selectPlan('06.12.2026');
    save(); await saved(2);
    expect(api.patchTask.mock.calls[1][1]).toEqual({ planned_on: '2026-12-06' });
    await user.click(planned());
    await user.click(screen.getByRole('button', { name: 'Убрать плановую дату' }));
    save(); await saved(3);
    expect(api.patchTask.mock.calls[2][1]).toEqual({ planned_on: null });
    expect(stored.task.due).toEqual({ kind: 'date', date: '2026-12-10' });
    expect(stored.task.planned_on).toBeNull();
  });

  it('permits a plan after the deadline with a warning and uses the application timezone for exact deadlines', async () => {
    stored.task.due = { kind: 'datetime', at: '2026-12-10T23:30:00Z', timezone: 'UTC' };
    const user = userEvent.setup(); mount({ timezone: 'Asia/Yekaterinburg' });
    selectPlan('11.12.2026');
    expect(screen.queryByText(/Плановая дата позже дедлайна/)).not.toBeInTheDocument();
    selectPlan('12.12.2026');
    expect(screen.getByText(/Плановая дата позже дедлайна/)).toBeInTheDocument();
    save(); await saved(1);
    expect(api.patchTask.mock.calls[0][1]).toEqual({ planned_on: '2026-12-12' });
    expect(stored.task.due).toEqual({ kind: 'datetime', at: '2026-12-10T23:30:00Z', timezone: 'UTC' });
    await user.click(screen.getByRole('button', { name: 'Убрать дедлайн' }));
    expect(screen.queryByText(/Плановая дата позже дедлайна/)).not.toBeInTheDocument();
    save(); await saved(2);
    expect(api.patchTask.mock.calls[1][1]).toEqual({ due: null });
    expect(stored.task.planned_on).toBe('2026-12-12');
  });

  it('warns for date-only deadlines and waits for planned edits to save before navigation', async () => {
    const user = userEvent.setup(); const ui = mount({ backLabel: 'Назад: Сегодня' });
    let resolve!: (value: TaskView) => void; api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    selectPlan('11.12.2026');
    expect(screen.getByText(/Плановая дата позже дедлайна/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Назад: Сегодня' }));
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument(); expect(ui.onNavigate).not.toHaveBeenCalled();
    expect(api.patchTask.mock.calls[0][1]).toEqual({ planned_on: '2026-12-11' });
    expect(planned()).toBeEnabled(); expect(planned()).toHaveTextContent('11.12.2026');
    stored = { ...stored, etag: 'saved', task: { ...stored.task, planned_on: '2026-12-11', revision: 2 } };
    await act(async () => resolve(stored));
    await waitFor(() => expect(ui.onNavigate).toHaveBeenCalledWith(null));
  });

  it('refreshes a clean card after MCP changes while retaining a dirty planned date', async () => {
    const ui = mount(); await waitFor(() => expect(api.getTask).toHaveBeenCalledTimes(1));
    stored = { ...stored, etag: 'external-one', task: { ...stored.task, planned_on: '2026-12-03' } };
    await act(async () => { await ui.client.invalidateQueries({ queryKey: ['task'] }); });
    await waitFor(() => expect(planned()).toHaveTextContent('03.12.2026'));
    selectPlan('04.12.2026');
    stored = { ...stored, etag: 'external-two', task: { ...stored.task, planned_on: '2026-12-06' } };
    await act(async () => { await ui.client.invalidateQueries({ queryKey: ['task'] }); });
    await screen.findByText('Ваша версия отличается от обновлённой. Какую сохранить?');
    expect(planned()).toHaveTextContent('04.12.2026'); expect(api.patchTask).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Принять обновлённую' }));
    expect(planned()).toHaveTextContent('06.12.2026'); expect(api.patchTask).not.toHaveBeenCalled();
  });

  it('rebases an explicit cleared plan onto a conflict without reverting the externally changed deadline', async () => {
    stored.task.planned_on = '2026-12-04';
    const external = { ...stored, etag: 'external', task: { ...stored.task, planned_on: '2026-12-05', due: { kind: 'date' as const, date: '2026-12-20' } } };
    const conflict: ApiError = { code: 'CONFLICT', message: 'Внешнее изменение', retryable: false, request_id: null, field_errors: {}, current: external };
    api.getTask.mockResolvedValueOnce(structuredClone(stored)).mockResolvedValue(external);
    api.patchTask.mockRejectedValueOnce(conflict);
    const user = userEvent.setup(); mount();
    await user.click(planned());
    await user.click(screen.getByRole('button', { name: 'Убрать плановую дату' }));
    save(); await screen.findByText('Ваша версия отличается от обновлённой. Какую сохранить?');
    expect(planned()).toHaveTextContent('Выбрать дату');
    await user.click(screen.getByRole('button', { name: 'Сохранить мои правки' }));
    await saved(2);
    expect(planned()).toHaveTextContent('Выбрать дату');
    expect(screen.getByLabelText('Дедлайн')).toHaveTextContent('20.12.2026');
    expect(api.patchTask.mock.calls[1][0].etag).toBe('external');
    expect(api.patchTask.mock.calls[1][1]).toEqual({ planned_on: null });
    expect(stored.task.due).toEqual({ kind: 'date', date: '2026-12-20' });
  });

  it('disables planning for read-only projects and reuses the mutation ID when retrying a lost response', async () => {
    stored.task.planned_on = '2026-12-04';
    const user = userEvent.setup(); const ui = mount({ canWrite: false });
    expect(planned()).toBeDisabled();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    ui.unmount(); mount();
    api.patchTask.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Ответ потерян', retryable: true, request_id: null, field_errors: {}, current: null });
    selectPlan('07.12.2026');
    save(); await screen.findByText('Ответ потерян');
    expect(planned()).toHaveTextContent('07.12.2026');
    await user.click(screen.getByRole('button', { name: 'Повторить сохранение' })); await saved(2);
    expect(api.patchTask.mock.calls[1][2]).toBe(api.patchTask.mock.calls[0][2]);
  });
});

it('autosaves painted dates with unrelated extensions and preserves them after a description edit', async () => {
  stored.task.planned_on = '2026-12-01';
  stored.task.extensions = { custom: 'preserve' };
  mount();
  fireEvent.click(screen.getByLabelText('Плановая дата'));
  fireEvent.mouseDown(screen.getByRole('button', { name: '07.12.2026' }), { button: 0 });
  fireEvent.mouseEnter(screen.getByRole('button', { name: '09.12.2026' }));
  fireEvent.mouseUp(window);
  save(); await saved(1);
  expect(api.patchTask.mock.calls[0][1]).toEqual({ planned_on: '2026-12-01', extensions: { custom: 'preserve', 'pts.planned_dates': ['2026-12-01', '2026-12-07', '2026-12-08', '2026-12-09'] } });
  fireEvent.change(screen.getByRole('textbox', { name: 'Описание' }), { target: { value: 'Описание' } });
  save(); await saved(2);
  expect(api.patchTask.mock.calls[1][1]).toEqual({ description: 'Описание' });
  expect(stored.task.extensions['pts.planned_dates']).toHaveLength(4);
});

it('focuses the title on any card open and moves directly to description with Tab and back', async () => {
  const user = userEvent.setup(); mount();
  const title = screen.getByRole('textbox', { name: 'Название' });
  expect(title).toHaveFocus();
  await user.keyboard('{End} ');
  expect(title).toHaveValue('Планировать подготовку ');
  await user.tab();
  expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveFocus();
  await user.tab();
  expect(screen.getByRole('textbox', { name: 'Итог' })).toHaveFocus();
  await user.tab({ shift: true });
  expect(screen.getByRole('textbox', { name: 'Описание' })).toHaveFocus();
  await user.tab({ shift: true });
  expect(screen.getByRole('textbox', { name: 'Название' })).toHaveFocus();
  expect(screen.getByRole('textbox', { name: 'Название' })).toHaveValue('Планировать подготовку ');
});

it('shows creation and completion days without times in the card', () => {
  stored.task.created_at = '2026-12-01T10:00:00Z';
  stored.task.status = 'done'; stored.task.outcome = 'Готово'; stored.task.completed_at = '2026-12-09T12:15:00Z';
  mount();
  expect(screen.getByText('Создана: 01.12.2026')).toBeVisible();
  expect(screen.getByText('Завершена: 09.12.2026')).toBeVisible();
});

it('leaves legacy dates blank in the card when they are unknown', () => {
  stored.task.status = 'done'; stored.task.outcome = 'Готово';
  stored.task.created_at = null; stored.task.completed_at = null;
  mount();
  expect(screen.queryByText(/^Создана:/)).not.toBeInTheDocument();
  expect(screen.queryByText(/^Завершена:/)).not.toBeInTheDocument();
});

it('rebases dirty multiple dates onto an external version without erasing its other metadata', async () => {
  stored.task.planned_on = '2026-12-01';
  stored.task.extensions = { custom: 'old', 'pts.planned_dates': ['2026-12-01', '2026-12-03'] };
  const ui = mount(); await waitFor(() => expect(api.getTask).toHaveBeenCalled());
  fireEvent.click(screen.getByLabelText('Плановая дата'));
  fireEvent.mouseDown(screen.getByRole('button', { name: '07.12.2026' }), { button: 0 }); fireEvent.mouseUp(window);
  stored = { ...stored, etag: 'fresh-multi', task: { ...stored.task, planned_on: '2026-12-02', extensions: { custom: 'fresh', remote: true, 'pts.planned_dates': ['2026-12-02', '2026-12-04'] } } };
  await act(async () => { await ui.client.invalidateQueries({ queryKey: ['task'] }); });
  await screen.findByText('Ваша версия отличается от обновлённой. Какую сохранить?');
  fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' }));
  await saved(1);
  expect(api.patchTask.mock.calls[0][0].etag).toBe('fresh-multi');
  expect(api.patchTask.mock.calls[0][1]).toEqual({ planned_on: '2026-12-01', extensions: { custom: 'fresh', remote: true, 'pts.planned_dates': ['2026-12-01', '2026-12-03', '2026-12-07'] } });
});
