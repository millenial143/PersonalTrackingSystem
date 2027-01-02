import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DiaryReprocess } from '../../../apps/desktop/src/DiaryReprocess';
const api = vi.hoisted(() => ({ syncRequest: vi.fn(), chooseDiaryTranscript: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const id = '11111111-1111-4111-8111-111111111111';
beforeEach(() => { vi.resetAllMocks(); });
describe('diary repeat processing', () => {
  it('validates UUID, keeps the request ID after a lost response and reports the queued state', async () => {
    const user = userEvent.setup(); const busy = vi.fn();
    render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={busy} onSyncDiary={vi.fn()} />);
    const button = screen.getByRole('button', { name: 'Обработать повторно' });
    expect(button).toBeDisabled();
    await user.type(screen.getByLabelText('UUID записи'), '../note.txt'); expect(button).toBeDisabled();
    await user.clear(screen.getByLabelText('UUID записи')); await user.type(screen.getByLabelText('UUID записи'), id);
    api.syncRequest.mockRejectedValueOnce(new Error('Ответ потерян')).mockResolvedValueOnce({ recording: { id, state: 'transcribed' } });
    await user.click(button); expect(await screen.findByRole('alert')).toHaveTextContent('Ответ потерян');
    const sent = api.syncRequest.mock.calls[0];
    expect(sent[0]).toBe('diary.reprocess'); expect(sent[1]).toEqual({ server_id: 'server', recording_id: id, request_id: expect.any(String) });
    await user.click(button); expect(await screen.findByRole('status')).toHaveTextContent('В очереди на обработку текста');
    expect(screen.queryByRole('button', { name: 'Получить результат в дневник' })).not.toBeInTheDocument();
    expect(api.syncRequest.mock.calls[1]).toEqual(sent); expect(busy.mock.calls).toEqual([[true], [false], [true], [false]]);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('extracts the ID from a selected TXT and leaves it intact when the picker is canceled', async () => {
    const user = userEvent.setup();
    render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={vi.fn()} onSyncDiary={vi.fn()} />);
    const picker = screen.getByRole('button', { name: 'Выбрать файл расшифровки…' });
    api.chooseDiaryTranscript.mockResolvedValueOnce(`${id}.TXT`).mockResolvedValueOnce(null).mockResolvedValueOnce('note.txt');
    await user.click(picker);
    expect(screen.getByLabelText('UUID записи')).toHaveValue(id);
    await user.click(picker);
    expect(screen.getByLabelText('UUID записи')).toHaveValue(id);
    await user.click(picker);
    expect(await screen.findByRole('alert')).toHaveTextContent('имя которого совпадает с UUID');
    expect(screen.getByLabelText('UUID записи')).toHaveValue('');
    expect(screen.getByRole('button', { name: 'Обработать повторно' })).toBeDisabled();
    expect(api.syncRequest).not.toHaveBeenCalled();
  });
  it('offers to retrieve the result only when the server reports readiness', async () => {
    const user = userEvent.setup(); const syncDiary = vi.fn().mockResolvedValue(true);
    render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={vi.fn()} onSyncDiary={syncDiary} />);
    await user.type(screen.getByLabelText('UUID записи'), id);
    api.syncRequest.mockResolvedValueOnce({ recording: { id, state: 'processing' } }).mockResolvedValueOnce({ recording: { id, state: 'ready' } });
    const refresh = screen.getByRole('button', { name: 'Проверить статус записи' });
    await user.click(refresh);
    expect(await screen.findByRole('status')).toHaveTextContent('Текст обрабатывается');
    expect(api.syncRequest).toHaveBeenLastCalledWith('diary.reprocess_status', { recording_id: id, server_id: 'server' });
    await user.click(refresh);
    expect(await screen.findByRole('status')).toHaveTextContent('Результат готов на сервере');
    await user.click(screen.getByRole('button', { name: 'Получить результат в дневник' }));
    expect(syncDiary).toHaveBeenCalledOnce();
    expect(await screen.findByText(/Синхронизация дневника завершена/)).toBeInTheDocument();
    api.syncRequest.mockRejectedValueOnce(new Error('Сервер недоступен'));
    await user.click(screen.getByRole('button', { name: 'Обработать повторно' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Сервер недоступен');
    expect(screen.queryByRole('button', { name: 'Получить результат в дневник' })).not.toBeInTheDocument();
  });
  it('blocks submission while settings are locked and preserves the entered UUID', async () => {
    const user = userEvent.setup(); const ui = render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={vi.fn()} onSyncDiary={vi.fn()} />);
    await user.type(screen.getByLabelText('UUID записи'), id);
    ui.rerender(<DiaryReprocess serverId="server" disabled onBusyChange={vi.fn()} onSyncDiary={vi.fn()} />);
    expect(screen.getByLabelText('UUID записи')).toHaveValue(id); expect(screen.getByLabelText('UUID записи')).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Обработать повторно' })).toBeDisabled(); expect(api.syncRequest).not.toHaveBeenCalled();
  });
  it('retries a failed recording without sending another reprocess request', async () => {
    const user = userEvent.setup();
    render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={vi.fn()} onSyncDiary={vi.fn()} />);
    await user.type(screen.getByLabelText('UUID записи'), id);
    api.syncRequest.mockResolvedValueOnce({ recording: { id, state: 'failed' } })
      .mockRejectedValueOnce(new Error('Ответ потерян'))
      .mockResolvedValueOnce({ recording: { id, state: 'transcribed' } });
    await user.click(screen.getByRole('button', { name: 'Проверить статус записи' }));
    const retry = await screen.findByRole('button', { name: 'Повторить попытку' });
    await user.click(retry);
    expect(await screen.findByRole('alert')).toHaveTextContent('Ответ потерян');
    await user.click(retry);
    expect(await screen.findByRole('status')).toHaveTextContent('В очереди на обработку текста');
    expect(api.syncRequest.mock.calls[1]).toEqual(['diary.reprocess_retry', { recording_id: id, server_id: 'server', request_id: expect.any(String) }]);
    expect(api.syncRequest.mock.calls[2]).toEqual(api.syncRequest.mock.calls[1]);
  });
});
