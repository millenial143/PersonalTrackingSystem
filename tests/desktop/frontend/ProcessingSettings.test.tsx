import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ProcessingSettings, type ProcessingConfig } from '../../../apps/desktop/src/ProcessingSettings';
const api = vi.hoisted(() => ({ syncRequest: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const config: ProcessingConfig = { schema_version: 2, task_prompt: 'Task prompt', diary_types: [{ id: 'diary', name: 'Дневник', enabled: true, append_date: true, correct_prompt: 'Correct diary', themes_prompt: 'Diary themes', title_prompt: 'Diary title' }, { id: 'thought', name: 'Мысль', enabled: true, append_date: false, correct_prompt: 'Correct thought', themes_prompt: 'Thought themes', title_prompt: 'Thought title' }] };
const initial = { server_id: 'server', config, local_hash: 'hash-one', etag: 'etag-one', pending: false, conflict: null };
beforeEach(() => { vi.resetAllMocks(); api.syncRequest.mockResolvedValue(initial); });
function mount() { const dirty = vi.fn(); render(<ProcessingSettings serverId="server" disabled={false} onDirtyChange={dirty} onBusyChange={vi.fn()} />); return dirty; }
describe('processing settings', () => {
  it('keeps task and per-type prompts separate, archives types, and saves durable offline changes before sending', async () => {
    const user = userEvent.setup(); const dirty = mount(); await user.click(screen.getByRole('button', { name: 'Открыть настройки обработки' }));
    await user.click(screen.getByText('Дневник')); await user.click(screen.getByText('Мысль'));
    await user.clear(screen.getByLabelText('Промпт исправления 2')); await user.type(screen.getByLabelText('Промпт исправления 2'), 'Only thought correction');
    await user.click(screen.getByLabelText('Тип включён 2'));
    expect(screen.getByLabelText('Промпт задач')).toHaveValue('Task prompt'); expect(screen.getByLabelText('Промпт исправления 1')).toHaveValue('Correct diary');
    expect(screen.getByLabelText('ID типа 1')).toHaveAttribute('readonly'); expect(dirty).toHaveBeenLastCalledWith(true); expect(screen.getByRole('button', { name: 'Синхронизировать настройки обработки' })).toBeDisabled();
    api.syncRequest.mockImplementation(async (method: string, params: { config?: ProcessingConfig }) => method === 'processing.save' ? { ...initial, config: params.config, pending: true, local_hash: 'hash-two' } : initial);
    await user.click(screen.getByRole('button', { name: 'Сохранить настройки обработки' }));
    await waitFor(() => expect(dirty).toHaveBeenLastCalledWith(false)); expect(screen.getByText(/ожидающие отправки/)).toBeVisible();
    expect(api.syncRequest).toHaveBeenCalledWith('processing.save', { server_id: 'server', local_hash: 'hash-one', config: { ...config, diary_types: [config.diary_types[0], { ...config.diary_types[1], enabled: false, correct_prompt: 'Only thought correction' }] } });
    expect(api.syncRequest).not.toHaveBeenCalledWith('processing.sync');
  });
  it('saves the combined metadata prompt and inherits it for newly created types', async () => {
    const current = { ...config, diary_types: [{ ...config.diary_types[0], metadata_prompt: 'JSON metadata' }, config.diary_types[1]] };
    api.syncRequest.mockResolvedValue({ ...initial, config: current });
    const user = userEvent.setup();
    mount();
    await user.click(screen.getByRole('button', { name: 'Открыть настройки обработки' }));
    await user.click(screen.getByText('Дневник'));
    expect(screen.queryByLabelText('Промпт тем 1')).toBeNull();
    await user.type(screen.getByLabelText('Промпт заголовка и тем 1'), ' revised');
    await user.click(screen.getByRole('button', { name: 'Добавить тип' }));
    expect(screen.getByLabelText('Промпт заголовка и тем 3')).toHaveValue('JSON metadata revised');
    await user.click(screen.getByRole('button', { name: 'Сохранить настройки обработки' }));
    expect(api.syncRequest).toHaveBeenLastCalledWith('processing.save', expect.objectContaining({
      config: expect.objectContaining({ diary_types: expect.arrayContaining([
        expect.objectContaining({ id: 'diary', metadata_prompt: 'JSON metadata revised' }),
      ]) }),
    }));
  });
  it('creates a type with a unique stable ID and usable copied prompts using only a name', async () => {
    const user = userEvent.setup(); mount(); await user.click(screen.getByRole('button', { name: 'Открыть настройки обработки' }));
    await user.click(screen.getByRole('button', { name: 'Добавить тип' })); await user.click(screen.getByText('Новый тип'));
    const id = (screen.getByLabelText('ID типа 3') as HTMLInputElement).value;
    expect(id).toMatch(/^type_[a-f0-9]{32}$/); expect(screen.getByLabelText('Промпт исправления 3')).toHaveValue('Correct diary');
    await user.clear(screen.getByLabelText('Название типа 3')); await user.type(screen.getByLabelText('Название типа 3'), 'Лекция');
    await user.click(screen.getByRole('button', { name: 'Сохранить настройки обработки' }));
    expect(api.syncRequest).toHaveBeenCalledWith('processing.save', expect.objectContaining({ config: { ...config, diary_types: [...config.diary_types, { ...config.diary_types[0], id, name: 'Лекция', append_date: false }] } }));
    expect(new Set([id, ...config.diary_types.map(type => type.id)]).size).toBe(3);
  });
  it('shows CAS conflict and requires explicit local/server selection without silent overwrite', async () => {
    const user = userEvent.setup(); mount(); api.syncRequest.mockResolvedValue({ ...initial, pending: true, conflict: { etag: 'remote-new', config: { ...config, task_prompt: 'Remote task' } } });
    await user.click(screen.getByRole('button', { name: 'Открыть настройки обработки' }));
    expect(screen.getByRole('alert')).toHaveTextContent('Настройки на сервере изменились'); expect(screen.getByLabelText('Промпт задач')).toBeDisabled();
    api.syncRequest.mockResolvedValue({ ...initial, pending: true, local_hash: 'resolved' });
    await user.click(screen.getByRole('button', { name: 'Оставить локальные настройки' }));
    expect(api.syncRequest).toHaveBeenCalledWith('processing.resolve', { server_id: 'server', local_hash: 'hash-one', choice: 'local' }); expect(await screen.findByLabelText('Промпт задач')).toHaveValue('Task prompt');
  });
  it('retains edited draft on local save failure and prevents adopting another server cache', async () => {
    const user = userEvent.setup(); const dirty = mount(); await user.click(screen.getByRole('button', { name: 'Открыть настройки обработки' }));
    await user.type(screen.getByLabelText('Промпт задач'), ' edited'); api.syncRequest.mockRejectedValue(new Error('disk unavailable'));
    await user.click(screen.getByRole('button', { name: 'Сохранить настройки обработки' })); expect(await screen.findByRole('alert')).toHaveTextContent('disk unavailable'); expect(screen.getByLabelText('Промпт задач')).toHaveValue('Task prompt edited'); expect(dirty).toHaveBeenLastCalledWith(true);
  });
});
