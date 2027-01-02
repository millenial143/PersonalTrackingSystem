import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { InstructionBook, InstructionInspection, ProjectView } from '../../../apps/desktop/src/contracts';
import type { InstructionPublishRequest } from '../../../apps/desktop/src/bridge';
import { BulkInstructionsDialog } from '../../../apps/desktop/src/BulkInstructionsDialog';
import { InstructionsEditor } from '../../../apps/desktop/src/ProjectInstructions';
import { previewTestBook, testGlobal } from './instructionTestFixtures';

const api = vi.hoisted(() => ({ bootstrap: vi.fn(), getInstructions: vi.fn(), getInstructionsStatus: vi.fn(), previewInstructions: vi.fn(), applyInstructions: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const global = testGlobal();
function project(id: string, name: string, path: string, availability: ProjectView['availability'] = 'available'): ProjectView {
  return { project_id: id, name, canonical_path: path, availability, etag: id, diagnostics: [], project: null };
}
const parent = project('parent', 'Основной', '/projects/main');
const child = project('child', 'Вложенный', '/projects/main/child');
const bulk = { kind: 'bulk' as const, global_etag: 'global' };
let projects: ProjectView[];
let states: Record<string, InstructionInspection>;
const close = vi.fn();

function state(id: string, overrides: Partial<InstructionInspection> = {}): InstructionInspection {
  return {
    project_id: id, path: `/projects/${id}/AGENTS.md`, status: 'outdated', action: 'write', protected: false,
    ticket: { project_id: id, intent: bulk, template_etag: `template-${id}`, file_etag: `file-${id}` }, message: '',
    ...overrides,
  };
}
function mount(editor = false, onBusyChange = vi.fn()) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  render(<QueryClientProvider client={client}>{editor ? <InstructionsEditor onBusyChange={onBusyChange} /> : <BulkInstructionsDialog template={global} onClose={close} />}</QueryClientProvider>);
}
beforeEach(() => {
  vi.resetAllMocks(); projects = [parent, child]; states = {};
  api.bootstrap.mockImplementation(async () => ({ projects, personal_project_id: 'personal' }));
  api.getInstructions.mockResolvedValue(global);
  api.previewInstructions.mockImplementation(async (book: InstructionBook) => previewTestBook(book));
  api.getInstructionsStatus.mockImplementation(async (id: string) => states[id] ?? state(id));
  api.applyInstructions.mockImplementation(async ({ ticket }: InstructionPublishRequest) => state(ticket.project_id, { status: 'current', action: 'none', ticket: null }));
});
async function loaded() { await waitFor(() => expect(screen.getByRole('button', { name: 'Выбрать все' })).toBeEnabled()); }
function checkbox(name: string) { return screen.getByRole('checkbox', { name }); }

describe('bulk common AGENTS instructions', () => {
  it('selects only eligible projects, shows hierarchy, and uses reviewed bulk tickets', async () => {
    projects.push(project('personal', 'Личное', ''), project('own', 'Свой шаблон', '/projects/own'), project('conflict', 'Конфликт', '/projects/conflict'), project('readonly', 'Только чтение', '/projects/readonly', 'read_only'));
    states = {
      personal: state('personal', { status: 'unavailable', ticket: null, action: 'none' }),
      own: state('own', { status: 'excluded', ticket: null, action: 'none', message: 'Собственный шаблон' }),
      conflict: state('conflict', { status: 'conflict', ticket: null, action: 'none' }),
      readonly: state('readonly', { status: 'read_only', ticket: null, action: 'none' }),
    };
    const user = userEvent.setup(); mount(); await loaded();
    expect(checkbox('Основной')).not.toBeChecked();
    expect(screen.queryByRole('checkbox', { name: 'Вложенный' })).not.toBeInTheDocument();
    await user.click(checkbox('Основной'));
    await user.click(screen.getByRole('button', { name: 'Развернуть пространство: Основной' }));
    expect(checkbox('Вложенный')).not.toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Выбрать все' }));
    expect(checkbox('Вложенный')).toBeChecked();
    for (const name of ['Личное', 'Свой шаблон', 'Конфликт', 'Только чтение']) expect(checkbox(name)).toBeDisabled();
    expect(api.getInstructionsStatus).toHaveBeenCalledWith('parent', bulk);
    expect(api.applyInstructions).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (2)' }));
    await screen.findByText('Обновлено: 2. Не обновлено: 0.');
    expect(api.applyInstructions.mock.calls.map(([request]) => request)).toEqual([
      { ticket: state('parent').ticket, request_id: expect.any(String) },
      { ticket: state('child').ticket, request_id: expect.any(String) },
    ]);
    expect(checkbox('Основной')).not.toBeChecked();
  });

  it('prioritizes the accessible protected indication even when a parent is unavailable, and still selects its child', async () => {
    projects = [{ ...parent, availability: 'unavailable' }, child];
    states.parent = state('parent', { status: 'excluded', protected: true, ticket: null, action: 'none', message: 'Папка недоступна' });
    const user = userEvent.setup(); mount(); await loaded();
    const protectedRow = checkbox('Основной');
    expect(protectedRow).toBeDisabled();
    expect(protectedRow).toHaveAccessibleDescription('Пространство защищено от общего обновления');
    expect(protectedRow.closest('label')?.querySelector('svg')).toBeInTheDocument();
    expect(screen.queryByText('Папка недоступна')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Выбрать все' }));
    expect(checkbox('Вложенный')).toBeChecked();
    expect(protectedRow).not.toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (1)' }));
    await screen.findByText('Обновлено: 1. Не обновлено: 0.');
    expect(api.applyInstructions).toHaveBeenCalledExactlyOnceWith({ ticket: state('child').ticket, request_id: expect.any(String) });
  });

  it('replays the exact old request separately after the row becomes protected and the global etag changes', async () => {
    api.applyInstructions.mockImplementationOnce(async () => { throw { code: 'IO_ERROR', message: 'Ответ потерян', retryable: true }; });
    const user = userEvent.setup(); mount(); await loaded();
    await user.click(checkbox('Основной'));
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (1)' }));
    await screen.findByText('Обновлено: 0. Не обновлено: 1.');
    states.parent = state('parent', { status: 'excluded', action: 'none', protected: true, ticket: null });
    api.getInstructions.mockResolvedValue({ ...global, etag: 'new-global' });
    await user.click(screen.getByRole('button', { name: 'Проверить заново' }));
    await waitFor(() => expect(checkbox('Основной')).toBeDisabled());
    expect(checkbox('Основной')).not.toBeChecked();
    expect(checkbox('Основной')).toHaveAccessibleDescription('Пространство защищено от общего обновления');
    await user.click(screen.getByRole('button', { name: 'Повторить отправку (1)' }));
    await screen.findByText('Обновлено: 1. Не обновлено: 0.');
    expect(api.applyInstructions.mock.calls[1][0]).toEqual(api.applyInstructions.mock.calls[0][0]);
    expect(api.getInstructions).toHaveBeenCalledTimes(1);
  });

  it('requires explicit recheck after conflict and uses a new request only for the newly reviewed snapshot', async () => {
    projects = [parent];
    api.applyInstructions.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Файл изменился', retryable: false });
    const user = userEvent.setup(); mount(); await loaded();
    await user.click(screen.getByRole('button', { name: 'Выбрать все' }));
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (1)' }));
    await screen.findByText('Файл изменился');
    expect(checkbox('Основной')).toBeDisabled();
    expect(screen.queryByRole('button', { name: /Повторить отправку/ })).not.toBeInTheDocument();
    api.bootstrap.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Не удалось перечитать проекты', retryable: true });
    await user.click(screen.getByRole('button', { name: 'Проверить заново' }));
    await screen.findByRole('alert');
    expect(checkbox('Основной')).toBeDisabled();
    expect(api.applyInstructions).toHaveBeenCalledTimes(1);
    states.parent = state('parent', { ticket: { ...state('parent').ticket!, file_etag: 'reviewed' } });
    await user.click(screen.getByRole('button', { name: 'Проверить заново' }));
    await loaded();
    await user.click(checkbox('Основной'));
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (1)' }));
    await screen.findByText('Обновлено: 1. Не обновлено: 0.');
    expect(api.applyInstructions.mock.calls[1][0].ticket.file_etag).toBe('reviewed');
    expect(api.applyInstructions.mock.calls[1][0].request_id).not.toBe(api.applyInstructions.mock.calls[0][0].request_id);
  });

  it('blocks fresh bulk publishing after the common etag changes', async () => {
    const user = userEvent.setup(); mount(); await loaded();
    await user.click(screen.getByRole('button', { name: 'Выбрать все' }));
    api.getInstructions.mockResolvedValueOnce({ ...global, etag: 'new-global' });
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (2)' }));
    await screen.findByText('Общий шаблон изменился. Закройте это окно и откройте выбор пространств заново.');
    expect(api.applyInstructions).not.toHaveBeenCalled();
  });

  it('blocks close during writes and keeps the outer editor busy and disabled while its modal is open', async () => {
    const user = userEvent.setup(); const busy = vi.fn(); mount(true, busy);
    const editor = await screen.findByRole('checkbox', { name: 'Проект и трекер' });
    await user.click(editor);
    expect(screen.getByRole('button', { name: 'Обновить в пространствах' })).toBeDisabled();
    await user.click(editor);
    await user.click(screen.getByRole('button', { name: 'Обновить в пространствах' }));
    await loaded(); expect(busy).toHaveBeenLastCalledWith(true); expect(editor).toBeDisabled();
    let finish!: (value: InstructionInspection) => void;
    api.applyInstructions.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    await user.click(checkbox('Основной'));
    await user.click(screen.getByRole('button', { name: 'Обновить выбранные (1)' }));
    await waitFor(() => expect(api.applyInstructions).toHaveBeenCalled());
    expect(screen.getByRole('button', { name: 'Закрыть обновление инструкций' })).toBeDisabled();
    await user.keyboard('{Escape}'); expect(screen.getByRole('dialog')).toBeInTheDocument();
    await act(async () => finish(state('parent', { status: 'current', action: 'none', ticket: null })));
    await screen.findByText('Обновлено: 1. Не обновлено: 0.');
    await user.click(screen.getByRole('button', { name: 'Закрыть обновление инструкций' }));
    await waitFor(() => expect(busy).toHaveBeenLastCalledWith(false)); expect(editor).toBeEnabled();
  });
});
