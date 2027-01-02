import type { ReactNode } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { SyncExitGuard } from '../../../apps/desktop/src/SyncExitGuard';
import { useCardWindowClose } from '../../../apps/desktop/src/cardWindowClose';
import { ApplicationSettingsDialog } from '../../../apps/desktop/src/DatabaseSettings';
import userEvent from '@testing-library/user-event';
import { previewTestBook, testBook, testGlobal } from './instructionTestFixtures';
import { readWindowClosePreference, saveWindowClosePreference } from '../../../apps/desktop/src/windowClosePreference';

const native = vi.hoisted(() => ({ isTauri: vi.fn(), onCloseRequested: vi.fn(), destroy: vi.fn(), stop: vi.fn() }));
const api = vi.hoisted(() => ({ syncRequest: vi.fn(), getInstructions: vi.fn(), previewInstructions: vi.fn(), setTrayExitReady: vi.fn(), hideMainToTray: vi.fn(), takeTrayQuitRequest: vi.fn() }));
vi.mock('@tauri-apps/api/core', async original => ({ ...await original<typeof import('@tauri-apps/api/core')>(), isTauri: native.isTauri }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => native }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), isDesktop: true, ...api }));
let close: (event: { preventDefault: () => void }) => void;
beforeEach(() => {
  const values = new Map<string, string>();
  Object.defineProperty(window, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  } });
  vi.resetAllMocks(); native.isTauri.mockReturnValue(true); native.destroy.mockResolvedValue(undefined);
  native.onCloseRequested.mockImplementation(async listener => { close = listener; return native.stop; });
  api.syncRequest.mockResolvedValue({ skipped: false });
  api.setTrayExitReady.mockResolvedValue(undefined);
  api.hideMainToTray.mockResolvedValue(undefined);
  api.takeTrayQuitRequest.mockResolvedValue(false);
  saveWindowClosePreference('ask');
  api.getInstructions.mockResolvedValue(testGlobal());
  api.previewInstructions.mockResolvedValue(previewTestBook(testBook));
});
function Card() { useCardWindowClose(action => action()); return <p>Карточка</p>; }
function mount(requestLeave: (action: () => void) => void = action => action(), children: ReactNode = <Card />, trayAvailable = false) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}><SyncExitGuard requestLeave={requestLeave} trayAvailable={trayAvailable}>{children}</SyncExitGuard></QueryClientProvider>);
}
describe('sync before native window exit', () => {
  it('asks on close and remembers hiding, while the tray Exit action still quits', async () => {
    const requestLeave = vi.fn((action: () => void) => action());
    mount(requestLeave, undefined, true);
    act(() => close({ preventDefault: vi.fn() }));
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Запомнить выбор' }));
    fireEvent.click(screen.getByRole('button', { name: 'Свернуть в трей' }));
    await waitFor(() => expect(readWindowClosePreference()).toBe('tray'));
    expect(api.hideMainToTray).toHaveBeenCalledOnce();
    expect(requestLeave).not.toHaveBeenCalled();
    expect(native.destroy).not.toHaveBeenCalled();
    act(() => close({ preventDefault: vi.fn() }));
    await waitFor(() => expect(api.hideMainToTray).toHaveBeenCalledTimes(2));
    api.takeTrayQuitRequest.mockResolvedValueOnce(true);
    await act(async () => close({ preventDefault: vi.fn() }));
    await waitFor(() => expect(native.destroy).toHaveBeenCalledOnce());
    expect(requestLeave).toHaveBeenCalledOnce();
  });
  it('keeps the window opened when the tray fails and offers a remembered quit', async () => {
    saveWindowClosePreference('tray');
    api.hideMainToTray.mockRejectedValueOnce('Системный трей сейчас недоступен.');
    mount(undefined, undefined, true);
    act(() => close({ preventDefault: vi.fn() }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Системный трей сейчас недоступен.');
    expect(native.destroy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('checkbox', { name: 'Запомнить выбор' }));
    fireEvent.click(screen.getByRole('button', { name: 'Выйти' }));
    await waitFor(() => expect(native.destroy).toHaveBeenCalledOnce());
    expect(readWindowClosePreference()).toBe('quit');
  });
  it('marks tray exit ready only after the native close listener is installed', async () => {
    let installed!: (stop: () => void) => void;
    native.onCloseRequested.mockImplementationOnce(() => new Promise(resolve => { installed = resolve; }));
    const ui = mount();
    expect(native.onCloseRequested).toHaveBeenCalledOnce();
    expect(api.setTrayExitReady).not.toHaveBeenCalled();
    await act(async () => installed(native.stop));
    expect(api.setTrayExitReady).toHaveBeenCalledExactlyOnceWith(true);
    ui.unmount();
    expect(api.setTrayExitReady.mock.calls).toEqual([[true], [false]]);
    expect(native.stop).toHaveBeenCalledOnce();
  });
  it('routes native close through the processing draft guard and keeps edits after cancelling discard and a background refresh', async () => {
    const user = userEvent.setup();
    const config = { schema_version: 2, task_prompt: 'Task prompt', diary_types: [{ id: 'diary', name: 'Дневник', enabled: true, append_date: true, correct_prompt: 'Correct', themes_prompt: 'Themes', title_prompt: 'Title' }] };
    api.syncRequest.mockImplementation(async (method: string) => {
      if (method === 'get') return { origin: 'https://example.test', has_token: true, ca_pem: '', server_id: 'server', diary_folder: '/tmp/diary', allow_loopback_http: false };
      if (method === 'conflicts') return { records: [], files: [], archive: [] };
      if (method === 'processing.get') return { server_id: 'server', config, local_hash: 'hash', etag: 'one', pending: false, conflict: null };
      return { skipped: false };
    });
    const database = { database_id: 'db', context: 'ctx', path: '/tmp/db.sqlite', schema_version: 1, available: true, message: null };
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><SyncExitGuard requestLeave={action => action()}><ApplicationSettingsDialog open onOpenChange={vi.fn()} database={database} onChanged={async () => {}} beforeSwitch={action => action()} /></SyncExitGuard></QueryClientProvider>);
    await user.click(screen.getByRole('tab', { name: 'Синхронизация' }));
    await user.click(screen.getByRole('button', { name: 'Настроить синхронизацию' }));
    await user.click(screen.getByRole('button', { name: 'Открыть настройки обработки' }));
    await user.type(screen.getByLabelText('Промпт задач'), ' draft');
    const exchanges = api.syncRequest.mock.calls.filter(([method]) => method === 'automatic').length;
    act(() => close({ preventDefault: vi.fn() }));
    expect(await screen.findByRole('button', { name: 'Остаться' })).toBeVisible();
    expect(native.destroy).not.toHaveBeenCalled();
    expect(api.syncRequest.mock.calls.filter(([method]) => method === 'automatic')).toHaveLength(exchanges);
    await user.click(screen.getByRole('button', { name: 'Остаться' }));
    await act(async () => { await client.invalidateQueries(); });
    expect(screen.getByLabelText('Промпт задач')).toHaveValue('Task prompt draft');
    act(() => close({ preventDefault: vi.fn() }));
    await user.click(await screen.findByRole('button', { name: 'Остаться' }));
    expect(screen.getByLabelText('Промпт задач')).toHaveValue('Task prompt draft');
    expect(native.destroy).not.toHaveBeenCalled();
    expect(api.syncRequest).not.toHaveBeenCalledWith('processing.save', expect.anything());
    api.syncRequest.mockRejectedValueOnce({ code: 'INTEGRATION_UNAVAILABLE', message: 'Не удалось отправить изменения' });
    act(() => close({ preventDefault: vi.fn() }));
    await user.click(await screen.findByRole('button', { name: 'Продолжить без сохранения' }));
    expect(await screen.findByText('Не удалось отправить изменения')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Вернуться в приложение' }));
    expect(screen.getByLabelText('Промпт задач')).toHaveValue('Task prompt draft');
    act(() => close({ preventDefault: vi.fn() }));
    await user.click(await screen.findByRole('button', { name: 'Остаться' }));
    expect(native.destroy).not.toHaveBeenCalled();
  });
  it('starts on window mount, flushes card first, waits for acknowledged exchange, and installs only one close listener', async () => {
    let flush!: () => void;
    mount(action => { flush = action; });
    await waitFor(() => expect(api.syncRequest).toHaveBeenCalledOnce());
    expect(api.syncRequest).toHaveBeenCalledWith('automatic');
    expect(native.onCloseRequested).toHaveBeenCalledOnce();
    let acknowledge!: () => void;
    api.syncRequest.mockImplementationOnce(() => new Promise<void>(resolve => { acknowledge = resolve; }));
    const preventDefault = vi.fn(); act(() => close({ preventDefault }));
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(api.syncRequest).toHaveBeenCalledOnce();
    act(() => flush());
    expect(await screen.findByRole('dialog')).toHaveTextContent('Отправляем изменения');
    expect(native.destroy).not.toHaveBeenCalled();
    act(() => close({ preventDefault }));
    expect(api.syncRequest).toHaveBeenCalledTimes(2);
    await act(async () => acknowledge());
    await waitFor(() => expect(native.destroy).toHaveBeenCalledOnce());
  });
  it('keeps the window open on offline errors and supports retry and return to app', async () => {
    mount(); await waitFor(() => expect(api.syncRequest).toHaveBeenCalledOnce());
    api.syncRequest.mockRejectedValueOnce({ code: 'INTEGRATION_UNAVAILABLE', message: 'Сервер недоступен' });
    act(() => close({ preventDefault: vi.fn() }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Сервер недоступен');
    expect(native.destroy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Вернуться в приложение' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    api.syncRequest.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Разрешите конфликт в настройках' });
    act(() => close({ preventDefault: vi.fn() }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Разрешите конфликт');
    fireEvent.click(screen.getByRole('button', { name: 'Повторить отправку' }));
    await waitFor(() => expect(native.destroy).toHaveBeenCalledOnce());
  });
  it('waits for pending local list mutations before sending the final exchange', async () => {
    const client = new QueryClient();
    const wrap = (pending: boolean) => <QueryClientProvider client={client}><SyncExitGuard requestLeave={action => action()} pendingWrites={pending}><p>Список</p></SyncExitGuard></QueryClientProvider>;
    const ui = render(wrap(true));
    await waitFor(() => expect(api.syncRequest).toHaveBeenCalledOnce());
    act(() => close({ preventDefault: vi.fn() }));
    expect(await screen.findByRole('status')).toHaveTextContent('Сохраняем изменения');
    expect(api.syncRequest).toHaveBeenCalledOnce(); expect(native.destroy).not.toHaveBeenCalled();
    ui.rerender(wrap(false));
    await waitFor(() => expect(native.destroy).toHaveBeenCalledOnce());
    expect(api.syncRequest).toHaveBeenCalledTimes(2);
  });
});
