import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DiaryReprocess } from './DiaryReprocess';
const api = vi.hoisted(() => ({ syncRequest: vi.fn() }));
vi.mock('./bridge', async original => ({ ...await original<typeof import('./bridge')>(), ...api }));
const id = '11111111-1111-4111-8111-111111111111';
beforeEach(() => { vi.resetAllMocks(); });
describe('diary repeat processing', () => {
  it('validates UUID, keeps the request ID after a lost response and reports queued/archive semantics', async () => {
    const user = userEvent.setup(); const busy = vi.fn();
    render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={busy} />);
    const button = screen.getByRole('button', { name: 'Обработать повторно' });
    expect(button).toBeDisabled();
    await user.type(screen.getByLabelText('UUID записи'), '../note.txt'); expect(button).toBeDisabled();
    await user.clear(screen.getByLabelText('UUID записи')); await user.type(screen.getByLabelText('UUID записи'), id);
    api.syncRequest.mockRejectedValueOnce(new Error('Ответ потерян')).mockResolvedValueOnce({ recording: { id } });
    await user.click(button); expect(await screen.findByRole('alert')).toHaveTextContent('Ответ потерян');
    const sent = api.syncRequest.mock.calls[0];
    expect(sent[0]).toBe('diary.reprocess'); expect(sent[1]).toEqual({ server_id: 'server', recording_id: id, request_id: expect.any(String) });
    await user.click(button); expect(await screen.findByRole('status')).toHaveTextContent('Old_pages');
    expect(api.syncRequest.mock.calls[1]).toEqual(sent); expect(busy.mock.calls).toEqual([[true], [false], [true], [false]]);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('blocks submission while settings are locked and preserves the entered UUID', async () => {
    const user = userEvent.setup(); const ui = render(<DiaryReprocess serverId="server" disabled={false} onBusyChange={vi.fn()} />);
    await user.type(screen.getByLabelText('UUID записи'), id);
    ui.rerender(<DiaryReprocess serverId="server" disabled onBusyChange={vi.fn()} />);
    expect(screen.getByLabelText('UUID записи')).toHaveValue(id); expect(screen.getByLabelText('UUID записи')).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Обработать повторно' })).toBeDisabled(); expect(api.syncRequest).not.toHaveBeenCalled();
  });
});
