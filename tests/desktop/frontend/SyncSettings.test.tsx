import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { SyncSettings } from '../../../apps/desktop/src/SyncSettings';
import { projectParents } from '../../../apps/desktop/src/hierarchy';
import type { ProjectView } from '../../../apps/desktop/src/contracts';
const api = vi.hoisted(() => ({ syncRequest: vi.fn(), chooseDatabaseFile: vi.fn(), changeDatabase: vi.fn(), chooseProjectFolder: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const settings = { origin: 'https://server.example', has_token: true, ca_pem: '', server_id: 'server', diary_folder: '/tmp/diary', allow_loopback_http: false };
const recurrenceConflict = {
  kind: 'recurrence', id: 'project/series', local_hash: 'series-hash',
  local: {
    'task:project/series': { title: 'Проверять отчёт', planned_on: '2026-12-25' },
    'task:project/local-run': { outcome: 'Локальный итог' },
  },
  remote: {
    value: {
      'task:project/series': { title: 'Проверять отчёт', planned_on: '2026-12-24' },
      'task:project/server-run': { outcome: 'Серверный итог' },
    },
    revision: 4, records: [],
  },
  reason: 'run_already_published',
};
function mount(disabled = false, focusConflicts?: number) {
  const onDirtyChange = vi.fn(); const onDatabaseChanged = vi.fn().mockResolvedValue(undefined);
  const client = new QueryClient();
  const view = render(<QueryClientProvider client={client}><SyncSettings focusConflicts={focusConflicts} disabled={disabled} onDirtyChange={onDirtyChange} onBusyChange={vi.fn()} onDatabaseChanged={onDatabaseChanged} beforeRestore={action => action()} /></QueryClientProvider>);
  return { onDirtyChange, onDatabaseChanged, client, ...view };
}
beforeEach(() => {
  vi.resetAllMocks();
  api.syncRequest.mockImplementation(async (method: string) => {
    if (method === 'get' || method === 'save') return settings;
    if (method === 'reset_binding') return { ...settings, server_id: null };
    if (method === 'test') return { server_id: 'server' };
    if (method === 'conflicts') return { records: [], files: [] };
    if (method === 'database') return { received: 2, conflicts: 0 };
    if (method === 'diary') return { sent: 0, received: 0, conflicts: 0, deletions: [{ id: 'file-1', name: 'note.md' }] };
    return {};
  });
});
describe('device synchronization settings', () => {
  it('opens and focuses the conflicts section when requested', async () => {
    mount(false, 1);
    const heading = await screen.findByRole('heading', { name: 'Конфликты синхронизации' });
    await waitFor(() => expect(heading).toHaveFocus());
    expect(api.syncRequest).toHaveBeenCalledWith('conflicts', { paged: true });
  });

  it('loads the archive ten at a time and uses the returned cursor', async () => {
    const user = userEvent.setup();
    const implementation = api.syncRequest.getMockImplementation()!;
    const archive = Array.from({ length: 10 }, (_, index) => ({
      archive_id: `entry-${index}`, kind: 'task', id: `task-${index}`, local: { title: `Архив ${index}` },
    }));
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => {
      if (method === 'conflicts') return { records: [], files: [], archive, next_archive: '100' };
      if (method === 'conflicts.archive') return { archive: [{ ...archive[0], archive_id: 'next', local: { title: 'Следующая запись' } }], next_archive: null };
      return implementation(method, ...args);
    });
    mount();
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    expect(await screen.findByText('Архив 9')).toBeVisible();
    expect(screen.queryByText('Следующая запись')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Загрузить ещё 10 из архива' }));
    expect(api.syncRequest).toHaveBeenCalledWith('conflicts.archive', { before: '100' });
    expect(await screen.findByText('Следующая запись')).toBeVisible();
  });

  it('selects across pages, keeps version checks and reports partial resolution', async () => {
    const user = userEvent.setup();
    const implementation = api.syncRequest.getMockImplementation()!;
    const records = Array.from({ length: 11 }, (_, i) => ({
      kind: 'task', id: `task-${i}`, local_hash: `hash-${i}`, local: { title: `Локальная ${i}` }, remote: null,
    }));
    const remaining = new Set(records.map(item => item.id));
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => {
      if (method === 'conflicts') return { records: records.filter(item => remaining.has(item.id)), files: [] };
      if (method === 'resolve') {
        const { id } = args[0] as { id: string };
        if (id === 'task-5') throw new Error('Серверная версия изменилась');
        remaining.delete(id);
        return { resolved: true };
      }
      return implementation(method, ...args);
    });
    mount();
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    expect(await screen.findByRole('checkbox', { name: 'Выбрать конфликт task-9' })).toBeVisible();
    expect(screen.queryByRole('checkbox', { name: 'Выбрать конфликт task-10' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('checkbox', { name: 'Выделить все' }));
    expect(screen.getByText('Выбрано: 11')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Принять серверные выбранные' }));
    expect(await screen.findByText(/Применено: 10. Ошибок: 1/)).toBeVisible();
    expect(api.syncRequest).toHaveBeenCalledWith('resolve', { kind: 'task', id: 'task-10', local_hash: 'hash-10', choice: 'server' });
    expect(screen.getByRole('checkbox', { name: 'Выбрать конфликт task-5' })).not.toBeChecked();
  });

  it('only offers whole-group conflict actions and disables unsafe move retries', async () => {
    const user = userEvent.setup();
    mount();
    const implementation = api.syncRequest.getMockImplementation()!;
    let resolved = false;
    const move = {
      kind: 'move', id: 'move-id', local_hash: 'move-hash', from: 'source', to: 'destination',
      local: { 'task:source/root': { title: 'Локальная задача' } },
      remote: { value: { 'task:destination/root': { title: 'Серверная задача' } } },
      message: 'Изменены подзадачи переноса.', retry_allowed: false,
      retry_reason: 'Для безопасного повтора нужен исходный проект.', queued_moves: 1,
      accept_requires_confirmation: true,
    };
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => {
      if (method === 'resolve') { resolved = true; return { resolved }; }
      if (method === 'conflicts') return {
        records: resolved ? [] : [move, { ...move, id: 'blocked-move', blocked: true }], files: [],
        archive: resolved ? [{ ...move, archive_id: 'move-archive' }] : [],
      };
      return implementation(method, ...args);
    });
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    const [available, blocked] = await screen.findAllByRole('article');
    expect(within(available).getByText(/Для безопасного повтора/)).toBeVisible();
    expect(within(available).getByRole('button', { name: 'Повторить перенос всей группы' })).toBeDisabled();
    expect(within(blocked).getByText(/Сначала разрешите конфликты связанных записей/)).toBeVisible();
    expect(within(blocked).queryByRole('button')).not.toBeInTheDocument();
    await user.click(within(available).getByRole('button', { name: 'Принять серверную версию группы' }));
    const dialog = within(screen.getByRole('alertdialog'));
    expect(dialog.getByText(/ссылки могут открывать другие файлы/)).toBeVisible();
    expect(dialog.getByText(/Архив конфликтов сохранит локальные данные задачи. Копии связанных файлов в архиве не создаются/)).toBeVisible();
    expect(api.syncRequest.mock.calls.some(([method]) => method === 'resolve')).toBe(false);
    await user.click(dialog.getByRole('button', { name: 'Отмена' }));
    await user.click(within(available).getByRole('button', { name: 'Принять серверную версию группы' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Принять перенос' }));
    expect(api.syncRequest).toHaveBeenCalledWith('resolve', { kind: 'move', id: 'move-id', local_hash: 'move-hash', choice: 'server', confirm: true });
    const archive = within(await screen.findByRole('region', { name: 'Архив конфликтов записей' }));
    expect(archive.getByText('перенос задачи · move-id')).toBeVisible();
  });
  it('cancels reset without requests and resets only after explicit confirmation', async () => {
    const user = userEvent.setup(); const ui = mount();
    const localTasks = [{ id: 'local-task' }]; ui.client.setQueryData(['tasks', 'local'], localTasks);
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    api.syncRequest.mockClear();
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    const dialog = screen.getByRole('alertdialog');
    expect(within(dialog).getByText(/Локальные пространства, задачи, база/)).toBeVisible();
    await user.click(within(dialog).getByRole('button', { name: 'Отмена' }));
    expect(api.syncRequest).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Сбросить привязку' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(api.syncRequest.mock.calls).toEqual([['reset_binding', { confirm: true, expected_server_id: 'server' }]]);
    expect(ui.client.getQueryData(['tasks', 'local'])).toBe(localTasks);
    expect(ui.onDirtyChange).not.toHaveBeenCalled();
    expect(api.changeDatabase).not.toHaveBeenCalled();
    expect(screen.getByLabelText('Адрес и порт сервера')).toHaveValue(settings.origin);
    expect(screen.getByLabelText('Ключ устройства')).toHaveValue('');
    expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Проверить подключение' })).toBeEnabled();
    await user.click(screen.getByRole('button', { name: 'Проверить подключение' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeEnabled());
    await user.click(screen.getByRole('button', { name: 'Синхронизировать базу' }));
    expect(await screen.findByText(/База синхронизирована/)).toBeVisible();
  });
  it('preserves dirty connection drafts and sends them only when saved after reset', async () => {
    const user = userEvent.setup(); const ui = mount();
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.clear(screen.getByLabelText('Адрес и порт сервера')); await user.type(screen.getByLabelText('Адрес и порт сервера'), 'https://new.example');
    await user.type(screen.getByLabelText('Ключ устройства'), 'new-secret');
    await user.click(screen.getByText('Сертификат и локальная разработка'));
    await user.type(screen.getByLabelText('Дополнительный CA (PEM)'), 'new-ca');
    await user.click(screen.getByRole('checkbox')); api.chooseProjectFolder.mockResolvedValue('/tmp/new-diary');
    await user.click(screen.getByRole('button', { name: 'Выбрать папку дневника…' }));
    await waitFor(() => expect(screen.getByText('Папка дневника: /tmp/new-diary')).toBeVisible());
    ui.onDirtyChange.mockClear(); api.syncRequest.mockClear();
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Сбросить привязку' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(api.syncRequest).toHaveBeenCalledTimes(1); expect(ui.onDirtyChange).not.toHaveBeenCalled();
    expect(screen.getByLabelText('Ключ устройства')).toHaveValue('new-secret');
    expect(screen.getByLabelText('Адрес и порт сервера')).toHaveValue('https://new.example');
    expect(screen.getByLabelText('Дополнительный CA (PEM)')).toHaveValue('new-ca');
    expect(screen.getByRole('checkbox')).toBeChecked();
    expect(screen.getByRole('button', { name: 'Проверить подключение' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Синхронизировать базу' })).toBeDisabled();
    expect(screen.getByText(/Сохраните подключение к новому серверу/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Сохранить подключение' }));
    expect(api.syncRequest).toHaveBeenCalledWith('save', { origin: 'https://new.example', token: 'new-secret', ca_pem: 'new-ca', server_id: null, has_token: true, diary_folder: '/tmp/new-diary', allow_loopback_http: true });
    await waitFor(() => expect(ui.onDirtyChange).toHaveBeenLastCalledWith(false));
    expect(screen.getByRole('button', { name: 'Проверить подключение' })).toBeEnabled();
  });
  it('keeps the binding and drafts on reset errors, and locks dismissal while resetting', async () => {
    const user = userEvent.setup(); mount();
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.type(screen.getByLabelText('Ключ устройства'), 'draft');
    let rejectReset!: (error: Error) => void;
    api.syncRequest.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectReset = reject; }));
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Сбросить привязку' }));
    expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…', hidden: true })).toBeDisabled();
    expect(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Отмена' })).toBeDisabled();
    await user.keyboard('{Escape}'); expect(screen.getByRole('alertdialog')).toBeVisible();
    rejectReset(new Error('Reset failed'));
    await waitFor(() => expect(within(screen.getByRole('alertdialog')).getByRole('alert')).toHaveTextContent('Reset failed'));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Отмена' }));
    expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeEnabled();
    expect(screen.getByLabelText('Ключ устройства')).toHaveValue('draft');
  });
  it('disables reset when no server is bound', async () => {
    api.syncRequest.mockResolvedValueOnce({ ...settings, server_id: null });
    const user = userEvent.setup(); mount(); await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    expect(await screen.findByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeDisabled();
  });
  it('disables reset for an externally locked settings form', async () => {
    const user = userEvent.setup(); const ui = mount();
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeEnabled();
    ui.rerender(<QueryClientProvider client={ui.client}><SyncSettings disabled onDirtyChange={ui.onDirtyChange} onBusyChange={vi.fn()} onDatabaseChanged={ui.onDatabaseChanged} beforeRestore={action => action()} /></QueryClientProvider>);
    expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeDisabled();
  });
  it('clears only old server conflict and deletion prompts after a successful reset', async () => {
    const user = userEvent.setup(); mount();
    const implementation = api.syncRequest.getMockImplementation()!;
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => method === 'conflicts' ? { records: [{ kind: 'task', id: 'old-task', local: { title: 'Local' }, local_hash: 'hash', remote: { value: { title: 'Remote' } } }], files: [] } : implementation(method, ...args));
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.click(screen.getByRole('button', { name: 'Синхронизировать дневник' }));
    expect(await screen.findByText('Конфликт: задача')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Подтвердить удаление файлов' })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Отмена' }));
    expect(screen.getByText('Конфликт: задача')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Сбросить привязку' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(screen.queryByText('Конфликт: задача')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Подтвердить удаление файлов' })).not.toBeInTheDocument();
  });
  it.each([
    ['local', 'Оставить локальную версию серии', /Локальные изменения серии будут отправлены/],
    ['server', 'Принять серверную версию серии', /Серверная версия серии принята/],
  ] as const)('shows both versions of the series and retains archived outcomes after the %s choice', async (choice, button, notice) => {
    const user = userEvent.setup(); mount();
    const implementation = api.syncRequest.getMockImplementation()!;
    let resolved = false;
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => {
      if (method === 'resolve') { resolved = true; return { resolved }; }
      if (method === 'conflicts') return {
        records: resolved ? [] : [recurrenceConflict], files: [],
        archive: resolved ? [{ ...recurrenceConflict, archive_id: 'archive-1', resolution: choice }] : [],
      };
      return implementation(method, ...args);
    });
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    const conflict = within(await screen.findByRole('article'));
    expect(conflict.getByRole('heading', { name: 'Конфликт: повторяющаяся задача' })).toBeVisible();
    expect(conflict.getByText('Проверять отчёт')).toBeVisible();
    expect(conflict.getByText(/Опубликованные выполнения сохраняются/)).toBeVisible();
    await user.click(conflict.getByText('Сравнить версии'));
    expect(conflict.getByText(/Локальный итог/)).toBeVisible();
    expect(conflict.getByText(/Серверный итог/)).toBeVisible();
    await user.click(conflict.getByRole('button', { name: button }));
    expect(api.syncRequest).toHaveBeenCalledWith('resolve', { kind: 'recurrence', id: 'project/series', local_hash: 'series-hash', choice });
    expect(await screen.findByText(notice)).toBeVisible();
    expect(screen.queryByRole('article')).not.toBeInTheDocument();
    const archive = within(screen.getByRole('region', { name: 'Архив конфликтов повторений' }));
    await user.click(archive.getByText('Проверять отчёт'));
    expect(archive.getByText(/Локальный итог/)).toHaveTextContent('Серверный итог');
    expect(archive.queryByRole('button')).not.toBeInTheDocument();
  });
  it('lets the user read blocked recurrence snapshots without offering a choice', async () => {
    const user = userEvent.setup(); mount();
    const implementation = api.syncRequest.getMockImplementation()!;
    const blockedConflict = { ...recurrenceConflict, blocked: true, reason: 'duplicate_published_run' };
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => method === 'conflicts'
      ? { records: [blockedConflict], files: [], archive: [{ ...blockedConflict, archive_id: 'archive-1' }] }
      : implementation(method, ...args));
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    const conflict = within(await screen.findByRole('article'));
    expect(conflict.getByText(/Выбор версии недоступен/)).toBeVisible();
    expect(conflict.queryByRole('button')).not.toBeInTheDocument();
    const archive = screen.getByRole('region', { name: 'Архив конфликтов повторений' });
    await user.click(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Сбросить привязку' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(screen.queryByRole('article')).not.toBeInTheDocument();
    await user.click(within(archive).getByText('Проверять отчёт'));
    expect(within(archive).getByText(/Локальный итог/)).toBeVisible();
  });
  it('shows absent server records and lets the user review a removed draft in the archive', async () => {
    const user = userEvent.setup(); mount();
    const implementation = api.syncRequest.getMockImplementation()!;
    const draft = { kind: 'task', id: 'project/draft', local_hash: 'draft-hash', local: { title: 'Черновик' }, remote: null, reason: 'dependent_records' };
    let resolved = false;
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => {
      if (method === 'resolve') { resolved = true; return { resolved }; }
      if (method === 'conflicts') return {
        records: resolved ? [] : [draft], files: [],
        archive: resolved ? [{ ...draft, archive_id: 'draft-archive', captured: { title: 'Отправленный черновик' } }] : [],
      };
      return implementation(method, ...args);
    });
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    const conflict = within(await screen.findByRole('article'));
    await user.click(conflict.getByText('Сравнить версии'));
    expect(conflict.getByText('Записи на сервере нет')).toBeVisible();
    await user.click(conflict.getByRole('button', { name: 'Удалить локальную запись' }));
    expect(api.syncRequest).toHaveBeenCalledWith('resolve', { kind: 'task', id: 'project/draft', local_hash: 'draft-hash', choice: 'server' });
    const archive = within(await screen.findByRole('region', { name: 'Архив конфликтов записей' }));
    await user.click(archive.getByText('Черновик'));
    expect(archive.getByText(/Отправленный черновик/)).toBeVisible();
  });
  it('refreshes the server binding when database sync first connects to a server', async () => {
    const user = userEvent.setup(); mount(); api.syncRequest.mockResolvedValueOnce({ ...settings, server_id: null });
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: 'Синхронизировать базу' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Сбросить привязку к серверу…' })).toBeEnabled());
  });
  it('keeps saved keys out of the input and saves edits before synchronization', async () => {
    const user = userEvent.setup(); const ui = mount(); await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    const key = await screen.findByLabelText('Ключ устройства'); expect(key).toHaveValue('');
    await user.type(key, 'new-secret'); expect(ui.onDirtyChange).toHaveBeenLastCalledWith(true);
    expect(screen.getByRole('button', { name: 'Синхронизировать базу' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: 'Сохранить подключение' }));
    await waitFor(() => expect(key).toHaveValue('')); expect(api.syncRequest).toHaveBeenCalledWith('save', expect.objectContaining({ token: 'new-secret' }));
    await user.click(screen.getByRole('button', { name: 'Синхронизировать базу' }));
    expect(await screen.findByText('База синхронизирована. Получено изменений: 2; конфликтов: 0.')).toBeVisible();
  });
  it('requires explicit confirmation before sending removed diary files', async () => {
    const user = userEvent.setup(); mount(); await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.click(await screen.findByRole('button', { name: 'Синхронизировать дневник' }));
    expect(api.syncRequest).toHaveBeenCalledWith('diary', { confirm_deletions: [] });
    await user.click(await screen.findByRole('button', { name: 'Подтвердить удаление файлов' }));
    expect(api.syncRequest).toHaveBeenCalledWith('diary', { confirm_deletions: ['file-1'] });
  });
  it('restores into a chosen new file before opening it', async () => {
    const user = userEvent.setup(); const ui = mount(); api.chooseDatabaseFile.mockResolvedValue('/tmp/new.sqlite3'); const database = { context: 'new' }; api.changeDatabase.mockResolvedValue(database);
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.click(await screen.findByRole('button', { name: 'Создать базу с сервера…' }));
    await waitFor(() => expect(ui.onDatabaseChanged).toHaveBeenCalledWith(database));
    expect(api.syncRequest).toHaveBeenCalledWith('restore', { path: '/tmp/new.sqlite3' });
    expect(api.changeDatabase).toHaveBeenCalledWith('open', '/tmp/new.sqlite3', expect.any(String));
  });
  it('uses portable hierarchy and safely breaks invalid cycles', () => {
    const projects = [
      { project_id: 'a', canonical_path: '', parent_project_id: 'b' },
      { project_id: 'b', canonical_path: '', parent_project_id: 'a' },
      { project_id: 'c', canonical_path: '', parent_project_id: 'b' },
    ] as ProjectView[];
    const parents = projectParents(projects); expect(parents.get('a')).toBeNull(); expect(parents.get('b')).toBe('a'); expect(parents.get('c')).toBe('b');
  });
});

describe('server backup and transcript import', () => {
  it('downloads the server backup only after selecting a file', async () => {
    const user = userEvent.setup();
    mount();
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    const backup = screen.getByRole('button', { name: 'Сохранить резервную копию сервера…' });
    api.chooseDatabaseFile.mockResolvedValueOnce(null).mockResolvedValueOnce('/tmp/pts-server-backup.tar');
    await user.click(backup);
    expect(api.syncRequest.mock.calls.some(([method]) => method === 'server.backup')).toBe(false);
    await user.click(backup);
    expect(api.chooseDatabaseFile).toHaveBeenCalledWith('server-backup');
    expect(api.syncRequest).toHaveBeenCalledWith('server.backup', { server_id: 'server', path: '/tmp/pts-server-backup.tar' });
    expect(await screen.findByText('Резервная копия сервера сохранена.')).toBeVisible();
  });

  it('selects a fallback type and reports imported and skipped transcripts', async () => {
    const user = userEvent.setup();
    mount();
    const implementation = api.syncRequest.getMockImplementation()!;
    api.syncRequest.mockImplementation(async (method: string, ...args: unknown[]) => {
      if (method === 'diary.import.types') return { types: [{ id: 'diary', name: 'Дневник' }, { id: 'idea', name: 'Идея' }] };
      if (method === 'diary.import') return { queued: 77, skipped: 3 };
      return implementation(method, ...args);
    });
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.click(screen.getByRole('button', { name: 'Обработать существующие расшифровки…' }));
    await user.selectOptions(await screen.findByRole('combobox', { name: 'Тип для записей без категории' }), 'idea');
    await user.click(screen.getByRole('button', { name: 'Отправить в обработку' }));
    expect(api.syncRequest).toHaveBeenCalledWith('diary.import', { server_id: 'server', diary_type: 'idea' });
    expect(await screen.findByText('Поставлено в очередь обработки: 77. Пропущено: 3.')).toBeVisible();
  });
});
