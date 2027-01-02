import { createRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { within, act, fireEvent, render, screen } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import type { TaskPatch } from '../../../apps/desktop/src/contracts';
import { TaskCard, type TaskCardHandle } from '../../../apps/desktop/src/TaskCard';

const api = vi.hoisted(() => ({ getTask: vi.fn(), patchTask: vi.fn(), createTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
let stored: TaskView;
const warning = 'Ваша версия отличается от обновлённой. Какую сохранить?';
const text = () => screen.getByRole('textbox', { name: 'Описание' });
const edit = (value: string) => fireEvent.change(text(), { target: { value } });
const tick = async (ms = 1000) => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); };
function fresh(patch: Partial<TaskView['task']>, revision = stored.task.revision + 1): TaskView {
  return { ...stored, etag: `version-${revision}`, task: { ...stored.task, ...patch, revision } };
}
async function mount(initialEditTitle = false) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const onNavigate = vi.fn(), navigationRef = createRef<TaskCardHandle>();
  render(<QueryClientProvider client={client}><TaskCard view={stored} views={[stored]} canWrite hasMore={false} loadingMore={false} loadMore={() => {}} onNavigate={onNavigate} navigationRef={navigationRef} projectName="Проект" initialEditTitle={initialEditTitle} /></QueryClientProvider>);
  await tick(1);
  const poll = (value: TaskView) => { stored = value; act(() => client.setQueryData(['task', value.task.project_id, value.task.id], value)); };
  return { client, onNavigate, navigationRef, poll };
}
beforeEach(() => {
  vi.useFakeTimers(); vi.resetAllMocks(); vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  stored = { task: { schema_version: 2, id: '43187c8d-e912-4e61-ac67-3fd247fc5dd7', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Задача 3', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, created_at: '2026-12-09T12:00:00Z', updated_at: '2026-12-09T12:00:00Z', completed_at: null, deleted_at: null, revision: 1, extensions: { custom: 'keep' } }, etag: 'initial', availability: 'available', committed: true, index_pending: false };
  api.getTask.mockImplementation(async () => structuredClone(stored));
  api.patchTask.mockImplementation(async (view: TaskView, patch: TaskPatch) => {
    stored = { ...view, etag: `version-${view.task.revision + 1}`, task: { ...view.task, ...patch, revision: view.task.revision + 1 } } as TaskView;
    return structuredClone(stored);
  });
});
afterEach(() => { vi.useRealTimers(); });

describe('card autosave and concurrent editing', () => {
  it('saves dirty valid edits every second, stays open and keeps focus editable during pending writes', async () => {
    const ui = await mount(); edit('Первый'); text().focus();
    let resolve!: (value: TaskView) => void; api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    await tick(998); expect(api.patchTask).not.toHaveBeenCalled(); await tick(1);
    expect(api.patchTask).toHaveBeenCalledTimes(1); expect(text()).not.toBeDisabled(); expect(text()).toHaveFocus();
    edit('Более новый ввод'); await tick(3000); expect(api.patchTask).toHaveBeenCalledTimes(1);
    await act(async () => resolve(fresh({ description: 'Первый' })));
    expect(text()).toHaveValue('Более новый ввод'); expect(text()).toHaveFocus();
    await tick(); expect(api.patchTask).toHaveBeenCalledTimes(2);
    expect(api.patchTask.mock.calls[1][1]).toEqual({ description: 'Более новый ввод' }); expect(ui.onNavigate).not.toHaveBeenCalled();
    await tick(3000); expect(api.patchTask).toHaveBeenCalledTimes(2);
  });

  it('does not send an empty editing title and selects all of a newly created title', async () => {
    await mount(true); const title = screen.getByRole('textbox', { name: 'Название' }) as HTMLTextAreaElement;
    expect(title).toHaveFocus(); expect(title.selectionStart).toBe(0); expect(title.selectionEnd).toBe('Задача 3'.length);
    fireEvent.change(title, { target: { value: '' } }); await tick(4000);
    expect(api.patchTask).not.toHaveBeenCalled(); expect(title).toHaveValue('');
  });

  it('preserves title spaces through autosave, polling and blur, then trims the acknowledged title on close', async () => {
    const ui = await mount(true); const title = screen.getByRole('textbox', { name: 'Название' });
    fireEvent.change(title, { target: { value: '  Новое название  ' } }); await tick();
    expect(api.patchTask.mock.calls[0][1]).toEqual({ title: '  Новое название  ' });
    expect(title).toHaveValue('  Новое название  ');
    ui.poll(fresh({ description: 'Внешнее описание' })); await tick(1);
    expect(title).toHaveValue('  Новое название  '); expect(screen.queryByText(warning)).not.toBeInTheDocument();
    fireEvent.blur(title); fireEvent.click(screen.getByRole('button', { name: 'Редактировать название' }));
    expect(screen.getByRole('textbox', { name: 'Название' })).toHaveValue('  Новое название  ');
    fireEvent.click(screen.getByRole('button', { name: 'Назад к пространству' })); await tick(1);
    expect(api.patchTask.mock.calls[1][1]).toEqual({ title: 'Новое название' });
    expect(api.patchTask.mock.calls[1][0].task.description).toBe('Внешнее описание');
    expect(ui.onNavigate).toHaveBeenCalledExactlyOnceWith(null);
  });

  it('keeps new title typing during a pending close write and trims the latest value before leaving', async () => {
    const ui = await mount(true); const title = screen.getByRole('textbox', { name: 'Название' });
    fireEvent.change(title, { target: { value: ' Первое ' } });
    let resolve!: (value: TaskView) => void; api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    fireEvent.keyDown(title, { key: 'Enter', ctrlKey: true });
    expect(api.patchTask.mock.calls[0][1]).toEqual({ title: 'Первое' });
    fireEvent.change(title, { target: { value: ' Второе  ' } });
    await act(async () => resolve(fresh({ title: 'Первое' }))); await tick(1);
    expect(api.patchTask.mock.calls[1][1]).toEqual({ title: 'Второе' });
    expect(ui.onNavigate).toHaveBeenCalledExactlyOnceWith(null);
  });

  it('counts surrounding spaces in the 300 character limit and rejects blank drafts on close', async () => {
    const ui = await mount(true); const title = screen.getByRole('textbox', { name: 'Название' });
    for (const value of [' '.repeat(5), ` ${'😀'.repeat(299)} `]) {
      fireEvent.change(title, { target: { value } }); await tick();
      fireEvent.click(screen.getByRole('button', { name: 'Назад к пространству' })); await tick(1);
      expect(api.patchTask).not.toHaveBeenCalled(); expect(ui.onNavigate).not.toHaveBeenCalled(); expect(title).toHaveValue(value);
    }
  });

  it('treats a title-space edit as a real draft when polling discovers a conflicting title', async () => {
    const ui = await mount(true); const title = screen.getByRole('textbox', { name: 'Название' });
    fireEvent.change(title, { target: { value: 'Задача 3 ' } }); ui.poll(fresh({ title: 'Чужое название' })); await tick(1);
    expect(screen.getByText(warning)).toBeVisible(); await tick(3000); expect(api.patchTask).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Назад к пространству' })); await tick(1);
    expect(ui.onNavigate).not.toHaveBeenCalled(); expect(title).toHaveValue('Задача 3 ');
    fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' })); await tick(1);
    expect(api.patchTask.mock.calls[0][1]).toEqual({ title: 'Задача 3 ' }); expect(title).toHaveValue('Задача 3 ');
  });

  it('pauses after a write error without retrying every second and retries with the same request ID', async () => {
    api.patchTask.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Нет записи', current: null, field_errors: {}, retryable: true, request_id: null });
    await mount(); edit('Черновик'); await tick(); expect(screen.getByText('Нет записи')).toBeVisible();
    await tick(6000); expect(api.patchTask).toHaveBeenCalledTimes(1); expect(text()).toHaveValue('Черновик');
    fireEvent.click(screen.getByRole('button', { name: 'Повторить сохранение' })); await tick(1);
    expect(api.patchTask).toHaveBeenCalledTimes(2); expect(api.patchTask.mock.calls[0][2]).toBe(api.patchTask.mock.calls[1][2]);
  });

  it('warns immediately on an external edit, pauses autosave, then accepts remote without writing', async () => {
    const ui = await mount(); edit('Мой черновик'); const remote = fresh({ description: 'Чужой текст' }); ui.poll(remote); await tick(1);
    expect(screen.getByText(warning)).toBeVisible(); await tick(5000); expect(api.patchTask).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Принять обновлённую' })); expect(text()).toHaveValue('Чужой текст');
    expect(screen.queryByText(warning)).not.toBeInTheDocument(); await tick(); expect(api.patchTask).not.toHaveBeenCalled();
  });

  it('compares only changed fields above the action and preserves a remote-only deadline', async () => {
    const ui = await mount();
    edit('Мой черновик');
    const remote = fresh({ due: { kind: 'date', date: '2027-01-03' } }); ui.poll(remote); await tick(1);
    const comparison = within(screen.getByRole('table', { name: 'Различия версий' }));
    expect(comparison.getByText('Дедлайн')).toBeVisible();
    expect(comparison.getByText('03.01.2027')).toBeVisible();
    expect(comparison.getByText('Это изменение сохранится в любом случае.')).toBeVisible();
    expect(comparison.queryByText('Название')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' })); await tick(1);
    expect(api.patchTask).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ etag: remote.etag }), { description: 'Мой черновик' }, expect.any(String));
  });

  it('rebases only user changes on the checked fresh etag, preserving foreign fields and extensions', async () => {
    const ui = await mount(); edit('Мой текст'); fireEvent.click(screen.getByRole('button', { name: 'Категория задачи' }));
    fireEvent.click(screen.getByRole('option', { name: 'Идея' }));
    const remote = fresh({ title: 'Новое название', outcome: 'Чужой итог', extensions: { custom: 'changed', extra: 42, 'pts.requires_user': true } }); ui.poll(remote); await tick(1);
    fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' })); await tick(1);
    expect(api.patchTask).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ etag: remote.etag }), { description: 'Мой текст', extensions: { custom: 'changed', extra: 42, 'pts.requires_user': true, 'pts.idea': true, 'pts.inactive': false } }, expect.any(String));
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Новое название'); expect(screen.getByRole('textbox', { name: 'Итог' })).toHaveValue('Чужой итог');
  });

  it('requires another explicit choice if the remote changes during preflight or a chosen save conflicts', async () => {
    const ui = await mount(); edit('Мой текст'); ui.poll(fresh({ description: 'Внешняя 2' })); await tick(1);
    const latest = fresh({ description: 'Внешняя 3' }); stored = latest;
    fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' })); await tick(1);
    expect(api.patchTask).not.toHaveBeenCalled(); expect(screen.getByText('Внешняя 3')).toBeVisible();
    const later = fresh({ description: 'Внешняя 4' });
    api.patchTask.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Ещё одна версия', current: later, field_errors: {}, retryable: false, request_id: null });
    fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' })); await tick(1);
    expect(api.patchTask).toHaveBeenCalledTimes(1); expect(screen.getByText(warning)).toBeVisible(); expect(screen.getByText('Внешняя 4')).toBeVisible();
    await tick(4000); expect(api.patchTask).toHaveBeenCalledTimes(1); expect(text()).toHaveValue('Мой текст');
  });

  it('accepts an equal external draft and refreshes untouched cards without a redundant conflict', async () => {
    const ui = await mount(); ui.poll(fresh({ description: 'Новое извне' })); await tick(1); expect(text()).toHaveValue('Новое извне');
    edit('Совпавший текст'); ui.poll(fresh({ description: 'Совпавший текст' })); await tick(1);
    expect(screen.queryByText(warning)).not.toBeInTheDocument(); await tick(3000); expect(api.patchTask).not.toHaveBeenCalled();
  });

  it('ignores a stale poll after acknowledging a newer own write', async () => {
    const ui = await mount(); const stale = structuredClone(stored); edit('Сохранено'); await tick();
    expect(stored.task.revision).toBe(2); act(() => ui.client.setQueryData(['task', stale.task.project_id, stale.task.id], stale)); await tick(1);
    expect(text()).toHaveValue('Сохранено'); expect(screen.queryByText(warning)).not.toBeInTheDocument();
    edit('Следующее'); await tick(); expect(api.patchTask.mock.calls[1][0].task.revision).toBe(2);
  });

  it('does not replace a newer polled conflict with an older preflight response', async () => {
    const ui = await mount(); edit('Мой текст'); ui.poll(fresh({ description: 'Внешняя 2' })); await tick(1);
    let resolve!: (value: TaskView) => void; const selected = stored;
    api.getTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    fireEvent.click(screen.getByRole('button', { name: 'Сохранить мои правки' }));
    ui.poll(fresh({ description: 'Внешняя 3' })); await tick(1); await act(async () => resolve(selected)); await tick(1);
    expect(api.patchTask).not.toHaveBeenCalled(); expect(screen.getByText('Внешняя 3')).toBeVisible(); expect(screen.getByText(warning)).toBeVisible();
  });

  it('creates a child by button with a numbered title and opens its title editor', async () => {
    const ui = await mount(); const child = fresh({ id: 'new-child', parent_task_id: stored.task.id, title: 'Задача 4' }); api.createTask.mockResolvedValue(child);
    expect(screen.queryByRole('textbox', { name: 'Новая подзадача' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Добавить подзадачу' })); await tick(1);
    expect(api.createTask).toHaveBeenCalledWith(stored.task.project_id, 'Задача 4', expect.any(String), { parent_task_id: stored.task.id });
    expect(ui.onNavigate).toHaveBeenCalledWith(child, true);
  });
});

describe('recurring tasks in the card', () => {
  it('saves valid schedule edits without dropping legacy extensions or submitting an empty interval', async () => {
    vi.setSystemTime(new Date('2026-12-10T12:00:00Z'));
    stored.task.extensions = { custom: 'keep', 'ltt.requires_user': true, 'pts.planned_dates': ['2026-12-17', '2026-12-18'] };
    stored.task.planned_on = '2026-12-17';
    const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    await mount();
    const open = () => fireEvent.click(screen.getByRole('button', { name: 'Повторение' }));
    const mode = () => screen.getByRole('combobox', { name: 'Режим' });
    const apply = () => screen.getByRole('button', { name: 'Применить' });
    open();
    fireEvent.change(mode(), { target: { value: 'interval' } });
    expect(screen.getByLabelText('Плановая дата')).toBeInTheDocument();
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Интервал в днях' }), { target: { value: '' } });
    expect(apply()).toBeDisabled();
    await tick();
    expect(api.patchTask).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Отмена' }));
    open();
    expect(mode()).toHaveValue('off');
    fireEvent.change(mode(), { target: { value: 'interval' } });
    fireEvent.click(apply());
    expect(screen.queryByLabelText('Плановая дата')).not.toBeInTheDocument();
    await tick();
    expect(api.patchTask.mock.calls[0][1]).toEqual({ extensions: {
      custom: 'keep', 'ltt.requires_user': true, 'pts.recurrence': { kind: 'interval', every_days: 1, start_on: '2026-12-17', timezone },
    } });
    open();
    fireEvent.change(mode(), { target: { value: 'weekdays' } });
    fireEvent.change(screen.getByLabelText('Начало повторения'), { target: { value: '2026-12-14' } });
    fireEvent.click(screen.getByRole('checkbox', { name: 'Пятница' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Понедельник' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Четверг' }));
    fireEvent.click(apply());
    await tick();
    expect(api.patchTask.mock.calls[1][1]).toEqual({ extensions: {
      custom: 'keep', 'ltt.requires_user': true, 'pts.recurrence': { kind: 'weekdays', start_on: '2026-12-14', timezone, weekdays: [1, 5] },
    } });
    open();
    fireEvent.change(mode(), { target: { value: 'off' } });
    fireEvent.click(apply());
    await tick();
    expect(api.patchTask.mock.calls[2][1]).toEqual({ extensions: { custom: 'keep', 'ltt.requires_user': true } });
  });

  it('unlocks at midnight in the schedule timezone and accepts the advanced task without a false polling conflict', async () => {
    vi.setSystemTime(new Date('2026-12-09T18:59:58Z'));
    stored.task.planned_on = '2026-12-10';
    stored.task.extensions['pts.recurrence'] = { kind: 'interval', every_days: 2, start_on: '2026-12-08', timezone: 'Asia/Yekaterinburg' };
    const ui = await mount();
    const complete = screen.getByRole('button', { name: 'Завершить задачу' });
    expect(complete).toBeDisabled();
    await tick(2000);
    expect(complete).toBeEnabled();
    let resolve!: (value: TaskView) => void; api.patchTask.mockReturnValueOnce(new Promise<TaskView>(done => { resolve = done; }));
    fireEvent.click(complete);
    expect(api.patchTask.mock.calls[0][1]).toEqual({ status: 'done' });
    const advanced = fresh({ planned_on: '2026-12-12', status: 'todo' });
    ui.poll(advanced);
    await tick(1);
    expect(screen.queryByText(warning)).not.toBeInTheDocument();
    await act(async () => resolve(advanced));
    expect(complete).toBeDisabled();
    expect(screen.getByText('12.12.2026')).toBeVisible();
    await tick(3000);
    expect(api.patchTask).toHaveBeenCalledTimes(1);
  });
});
