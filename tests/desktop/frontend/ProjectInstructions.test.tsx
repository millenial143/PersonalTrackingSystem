import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { InstructionBook, InstructionInspection, InstructionSettingsV2 } from '../../../apps/desktop/src/contracts';
import type { InstructionSaveRequest } from '../../../apps/desktop/src/bridge';
import { InstructionsEditor, ProjectInstructions } from '../../../apps/desktop/src/ProjectInstructions';
import { previewTestBook, testBook, testBuiltins, testGlobal } from './instructionTestFixtures';

const api = vi.hoisted(() => ({ getInstructions: vi.fn(), previewInstructions: vi.fn(), saveInstructions: vi.fn(), getInstructionsStatus: vi.fn(), applyInstructions: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async original => ({ ...await original<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const projectId = 'c0d45116-cba7-4a46-903e-5a6bf80661f4';
const ids = { custom: '44fa76ac-de39-44ad-96ca-a754a5962436' };
let common: InstructionSettingsV2;
let local: InstructionSettingsV2;
let status: InstructionInspection;

function mount(project = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  render(<QueryClientProvider client={client}>{project ? <ProjectInstructions projectId={projectId} projectName="Проект" /> : <InstructionsEditor />}</QueryClientProvider>);
  return client;
}
async function openProject(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole('button', { name: 'AGENTS.md' }));
  await screen.findByRole('region', { name: 'Предпросмотр инструкций' });
}
function preview() { return screen.getByLabelText('Текст предпросмотра'); }
function protect() { return screen.getByRole('checkbox', { name: 'Защитить пространство от общего обновления' }); }
function inherited() { return screen.getByRole('checkbox', { name: 'Использовать общий шаблон' }); }
function saveButton() { return screen.getByRole('button', { name: 'Сохранить шаблон' }); }

beforeEach(() => {
  vi.resetAllMocks();
  common = testGlobal();
  local = {
    project_id: projectId, etag: 'local', value: { scope: 'project', mode: 'inherit', own: null, protected: false },
    global: { book: testBook, etag: 'global' }, builtins: testBuiltins,
  };
  status = { project_id: projectId, path: '/tmp/project/AGENTS.md', status: 'missing', message: 'Файл ещё не создан', protected: false,
    action: 'write', ticket: { project_id: projectId, intent: { kind: 'direct' }, file_etag: null, template_etag: 'template' } };
  api.getInstructions.mockImplementation(async (id?: string) => structuredClone(id ? local : common));
  api.previewInstructions.mockImplementation(async (book: InstructionBook) => previewTestBook(book));
  api.getInstructionsStatus.mockImplementation(async () => structuredClone(status));
  api.saveInstructions.mockImplementation(async ({ project_id, value }: InstructionSaveRequest) => {
    const updated = { ...(project_id ? local : common), value, etag: crypto.randomUUID() };
    if (project_id) local = updated; else common = updated;
    return structuredClone(updated);
  });
  api.applyInstructions.mockImplementation(async () => {
    status = { ...status, status: 'current', action: 'none', ticket: null, message: 'Файл актуален' };
    return structuredClone(status);
  });
});

describe('project AGENTS instructions UI', () => {
  it('saves protection independently of inheritance and still explicitly publishes a direct ticket', async () => {
    const user = userEvent.setup(); mount(); await screen.findByText('Инструкции не добавлены');
    expect(api.applyInstructions).not.toHaveBeenCalled();
    await openProject(user);
    expect(inherited()).toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Проект и трекер' })).toBeDisabled();
    await user.click(protect());
    expect(screen.getByRole('button', { name: 'Создать / дополнить AGENTS.md' })).toBeDisabled();
    await user.click(saveButton());
    await screen.findByText('Шаблон сохранён.');
    expect(api.saveInstructions).toHaveBeenCalledExactlyOnceWith({
      project_id: projectId, value: { scope: 'project', mode: 'inherit', own: null, protected: true },
      expected_etag: 'local', request_id: expect.any(String),
    });
    expect(api.applyInstructions).not.toHaveBeenCalled();
    const ticket = status.ticket;
    await user.click(screen.getByRole('button', { name: 'Создать / дополнить AGENTS.md' }));
    await screen.findByText('Управляемый блок AGENTS.md проверен и обновлён.');
    expect(api.applyInstructions).toHaveBeenCalledExactlyOnceWith({ ticket, request_id: expect.any(String) });
  });

  it('copies a project book once and retains its exact saved own book while inheriting', async () => {
    const user = userEvent.setup(); const client = mount(); await openProject(user);
    await user.click(inherited());
    expect(screen.getByText(/независимая копия/)).toBeVisible();
    await user.click(screen.getByRole('checkbox', { name: 'Работа и итог' }));
    await user.click(saveButton());
    await screen.findByText('Шаблон сохранён.');
    expect(api.saveInstructions.mock.calls[0][0]).toMatchObject({
      project_id: projectId, source_global_etag: 'global',
      value: { scope: 'project', mode: 'own', own: { modules: expect.arrayContaining([expect.objectContaining({ id: 'workflow-v1', enabled: true })]) } },
    });
    const copied = api.saveInstructions.mock.calls[0][0].value.own;
    await user.click(inherited());
    await user.click(saveButton());
    await screen.findByText('Шаблон сохранён.');
    expect(api.saveInstructions.mock.calls[1][0].value).toEqual({ scope: 'project', mode: 'inherit', own: copied, protected: false });
    expect(api.saveInstructions.mock.calls[1][0]).not.toHaveProperty('source_global_etag');
    local = { ...local, etag: 'inherited-update', global: { etag: 'changed-global', book: {
      modules: testBook.modules.map(module => ({ ...module, enabled: false })),
    } } };
    await act(async () => { await client.invalidateQueries({ queryKey: ['instructions', projectId] }); });
    await screen.findByText(/Модули не выбраны/);
    await user.click(inherited());
    expect(screen.getByRole('checkbox', { name: 'Работа и итог' })).toBeChecked();
  });

  it('keeps opaque CRLF and unchecked bodies when saving policy without editing text', async () => {
    const opaque = 'Авторский текст\r\n\r\nХвост  \r\n';
    const book: InstructionBook = { modules: [
      ...testBook.modules.map(module => ({ ...module, enabled: false })),
      { kind: 'legacy', id: 'legacy', enabled: true, text: opaque },
      { kind: 'custom', id: ids.custom, enabled: false, title: 'Другой модуль', text: 'Выключенный текст\r\n' },
    ] };
    local = { ...local, value: { scope: 'project', mode: 'own', own: book, protected: false } };
    const user = userEvent.setup(); mount(); await openProject(user);
    await waitFor(() => expect(preview().textContent).toBe(opaque));
    await user.click(protect());
    await user.click(saveButton());
    await screen.findByText('Шаблон сохранён.');
    expect(api.saveInstructions.mock.calls[0][0].value).toEqual({ scope: 'project', mode: 'own', own: book, protected: true });
  });

  it('can preserve a historical opaque entry while its unsafe preview blocks publication', async () => {
    const book: InstructionBook = { modules: [
      ...testBook.modules, { kind: 'legacy', id: 'legacy', enabled: true, text: 'Исторический текст' },
    ] };
    local = { ...local, value: { scope: 'project', mode: 'own', own: book, protected: false } };
    status = { ...status, status: 'conflict', action: 'none', ticket: null };
    api.previewInstructions.mockResolvedValue({ text: null, error: 'Сохранённый текст содержит служебный маркер.' });
    const user = userEvent.setup(); mount(); await openProject(user);
    expect(await screen.findByRole('alert')).toHaveTextContent('Отключите или исправьте модуль');
    expect(screen.getByRole('button', { name: 'Создать / дополнить AGENTS.md' })).toBeDisabled();
    await user.click(protect());
    await user.click(saveButton());
    await screen.findByText('Шаблон сохранён.');
    expect(api.saveInstructions.mock.calls[0][0].value).toEqual({ scope: 'project', mode: 'own', own: book, protected: true });
    expect(api.applyInstructions).not.toHaveBeenCalled();
  });

  it('requires explicit replacement and retains the original Global etag when saving a copied module conflicts', async () => {
    const original = { kind: 'custom' as const, id: ids.custom, enabled: true, title: 'Своя версия', text: 'Локальный текст' };
    const shared = { ...original, title: 'Общий модуль', text: 'Общий текст' };
    local = { ...local, global: { etag: 'original-global', book: { modules: [...testBook.modules, shared] } }, value: { scope: 'project', mode: 'own', own: { modules: [...testBook.modules, original] }, protected: false } };
    const user = userEvent.setup(); const client = mount(); await openProject(user);
    await user.selectOptions(screen.getByLabelText('Модуль общего шаблона'), ids.custom);
    await user.click(screen.getByRole('button', { name: 'Копировать из общих' }));
    expect(screen.getByRole('checkbox', { name: 'Своя версия' })).toBeChecked();
    expect(saveButton()).toBeDisabled();
    await user.click(screen.getByRole('button', { name: 'Заменить копией' }));
    expect(screen.getByRole('checkbox', { name: 'Общий модуль' })).toBeChecked();
    local = { ...local, global: { ...local.global!, etag: 'different-global' } };
    await act(async () => { await client.invalidateQueries({ queryKey: ['instructions', projectId] }); });
    api.saveInstructions.mockRejectedValueOnce({ code: 'CONFLICT', message: 'Источник копии изменился', retryable: false });
    await user.click(saveButton());
    await screen.findByText('Источник копии изменился');
    expect(api.saveInstructions.mock.calls[0][0]).toMatchObject({ source_global_etag: 'original-global' });
    expect(screen.getByRole('checkbox', { name: 'Общий модуль' })).toBeChecked();
  });

  it('uses the explicit clear action and retries a lost reply using the frozen ticket after refresh', async () => {
    const ticket = status.ticket;
    status = { ...status, status: 'outdated', action: 'clear' };
    const user = userEvent.setup(); const client = mount(); await openProject(user);
    api.applyInstructions.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Ответ потерян', retryable: true });
    await user.click(screen.getByRole('button', { name: 'Очистить управляемый блок' }));
    await screen.findByText('Ответ потерян');
    status = { ...status, status: 'current', action: 'none', ticket: null };
    await act(async () => { await client.invalidateQueries({ queryKey: ['instructions-status', projectId] }); });
    await user.click(screen.getByRole('button', { name: 'Повторить отправку' }));
    await screen.findByText('Управляемый блок AGENTS.md проверен и обновлён.');
    expect(api.applyInstructions.mock.calls[0][0]).toEqual({ ticket, request_id: expect.any(String) });
    expect(api.applyInstructions.mock.calls[1][0]).toEqual(api.applyInstructions.mock.calls[0][0]);
  });

  it('retains the unsaved draft when cancelling close and blocks file conflicts', async () => {
    status = { ...status, status: 'conflict', action: 'none', ticket: null };
    const user = userEvent.setup(); mount(); await openProject(user);
    expect(screen.getByRole('button', { name: 'Создать / дополнить AGENTS.md' })).toBeDisabled();
    await user.click(protect());
    await user.click(screen.getByRole('button', { name: 'Закрыть инструкции пространства' }));
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Остаться' }));
    expect(protect()).toBeChecked();
    expect(saveButton()).toBeEnabled();
    expect(api.applyInstructions).not.toHaveBeenCalled();
  });

  it('releases the parent navigation guard when an open project editor is unmounted', async () => {
    const user = userEvent.setup();
    const onOpenChange = vi.fn();
    const ui = render(<QueryClientProvider client={new QueryClient()}>
      <ProjectInstructions projectId={projectId} projectName="Проект" onOpenChange={onOpenChange} />
    </QueryClientProvider>);
    await openProject(user);
    expect(onOpenChange).toHaveBeenCalledExactlyOnceWith(true);
    ui.unmount();
    expect(onOpenChange.mock.calls).toEqual([[true], [false]]);
  });

  it('edits named custom modules, copies builtins, and saves the ordered book without writing any files', async () => {
    const user = userEvent.setup(); mount(false);
    await user.click(await screen.findByRole('button', { name: 'Копировать «Проект и трекер»' }));
    expect(screen.getByRole('textbox', { name: 'Текст модуля' })).toHaveValue('Правило трекера\n');
    expect(screen.getByRole('checkbox', { name: 'Копия: Проект и трекер' })).not.toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Добавить модуль' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Название модуля' }), { target: { value: 'Свой модуль' } });
    fireEvent.change(screen.getByRole('textbox', { name: 'Текст модуля' }), { target: { value: 'Новый текст' } });
    await user.click(screen.getByRole('button', { name: 'Удалить «Копия: Проект и трекер»' }));
    await user.click(screen.getByRole('button', { name: 'Отмена' }));
    expect(screen.getByRole('checkbox', { name: 'Копия: Проект и трекер' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Удалить «Копия: Проект и трекер»' }));
    await user.click(screen.getByRole('button', { name: 'Удалить модуль' }));
    expect(screen.queryByRole('checkbox', { name: 'Копия: Проект и трекер' })).not.toBeInTheDocument();
    await waitFor(() => expect(preview().textContent).toBe('Правило трекера\nНовый текст'));
    await user.click(saveButton());
    await screen.findByText('Шаблон сохранён.');
    expect(api.saveInstructions.mock.calls[0][0].value.book.modules).toEqual([
      ...testBook.modules, { kind: 'custom', id: expect.any(String), enabled: true, title: 'Свой модуль', text: 'Новый текст' },
    ]);
    expect(api.applyInstructions).not.toHaveBeenCalled();
  });

  it('does not replace a newer empty preview with a delayed older result', async () => {
    let finish!: (value: { text: string; error: null }) => void;
    api.previewInstructions.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const user = userEvent.setup(); mount(false);
    const tracker = await screen.findByRole('checkbox', { name: 'Проект и трекер' });
    await waitFor(() => expect(api.previewInstructions).toHaveBeenCalledOnce());
    await user.click(tracker);
    await screen.findByText(/Модули не выбраны/);
    await act(async () => finish({ text: 'Старый текст', error: null }));
    expect(screen.queryByText('Старый текст')).not.toBeInTheDocument();
    expect(screen.getByText(/Модули не выбраны/)).toBeVisible();
  });
});
