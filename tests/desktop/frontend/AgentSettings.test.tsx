import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { AgentSettingsDialog } from '../../../apps/desktop/src/AgentSettings';
import { createQueryClient } from '../../../apps/desktop/src/App';
import type { AccessCreate, AccessUpdate, ProfileView, ProjectView } from '../../../apps/desktop/src/contracts';

const api = vi.hoisted(() => ({ listAgentProfiles: vi.fn(), createAgentProfile: vi.fn(), updateAgentProfile: vi.fn(), revokeAgentProfile: vi.fn(), agentConfiguration: vi.fn(), testAgentService: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api, isDesktop: true }));
const personalId = '25a206c4-df43-4901-943e-aeb909c1dc6e';
const projectId = '79b85c73-2137-4550-9da2-e1b3e87d56fc';
const profileId = '4b23938f-4e60-4edb-b707-648235bb08ba';
const date = '2026-11-29T12:00:00Z';
const config = JSON.stringify({ mcpServers: { 'personal-tracking-system': { command: '/home/user/Приложения/Personal Tracking System.AppImage', args: ['--pts-cli', 'mcp', '--profile', profileId, '--data-dir', '/home/user/Данные трекера'] } } }, null, 2);
function project(id: string, name: string): ProjectView { return { project_id: id, name, canonical_path: '/tmp/project', availability: 'available', etag: 'project', diagnostics: [], project: null }; }
function profile(): ProfileView { return { profile: { id: profileId, name: 'Помощник', project_ids: [projectId], auto_add_projects: false, write: false, project_context: false, enabled: true, created_at: date, updated_at: date, revision: 1 }, etag: 'profile-one', last_used_at: null, last_error: null }; }
let views: ProfileView[];
function mount(projects = [project(personalId, 'Личное'), project(projectId, 'PaintIt')]) {
  const client = createQueryClient();
  const tree = (next: ProjectView[]) => <QueryClientProvider client={client}><AgentSettingsDialog open onOpenChange={() => {}} projects={next} /></QueryClientProvider>;
  const rendered = render(tree(projects));
  return { ...rendered, replaceProjects: (next: ProjectView[]) => rendered.rerender(tree(next)) };
}
beforeEach(() => {
  vi.resetAllMocks(); views = [];
  api.listAgentProfiles.mockImplementation(async () => ({ profiles: structuredClone(views) }));
  api.createAgentProfile.mockImplementation(async (input: AccessCreate) => { const result = profile(); result.profile = { ...result.profile, name: input.name, project_ids: input.project_ids ?? [], auto_add_projects: input.auto_add_projects ?? false, write: input.write ?? false, project_context: input.project_context ?? false }; views.push(result); return structuredClone(result); });
  api.updateAgentProfile.mockImplementation(async (input: AccessUpdate) => { const result = { ...views[0], etag: 'profile-two', profile: { ...views[0].profile, name: input.name, project_ids: input.project_ids, auto_add_projects: input.auto_add_projects ?? false, write: input.write, project_context: input.project_context, enabled: input.enabled, revision: 2 } }; views = [result]; return structuredClone(result); });
  api.revokeAgentProfile.mockImplementation(async () => { views = [{ ...views[0], etag: 'revoked', profile: { ...views[0].profile, enabled: false } }]; return structuredClone(views[0]); });
  api.agentConfiguration.mockResolvedValue(config);
  api.testAgentService.mockResolvedValue({ service_version: '0.3.0' });
});

describe('P03 agent settings', () => {
  it('starts with no projects and read-only rights, creates only the explicit selection and exposes a secret-free configuration', async () => {
    const user = userEvent.setup(); mount();
    expect(screen.getByRole('checkbox', { name: 'Личное' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'PaintIt' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Автоматически разрешать новые пространства' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Создавать и изменять задачи' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Передавать пути пространств и прикреплённых файлов' })).not.toBeChecked();
    await user.type(screen.getByRole('textbox', { name: 'Название профиля' }), 'Читатель проекта');
    await user.click(screen.getByRole('checkbox', { name: 'PaintIt' }));
    await user.click(screen.getByRole('button', { name: 'Создать профиль' }));
    const text = await screen.findByRole('textbox', { name: 'Конфигурация MCP' });
    expect(api.createAgentProfile).toHaveBeenCalledWith({ name: 'Читатель проекта', project_ids: [projectId], auto_add_projects: false, write: false, project_context: false, request_id: expect.any(String) });
    expect(text).toHaveValue(config); expect(text).toHaveAttribute('readonly');
    expect((text as HTMLTextAreaElement).value).not.toMatch(/credential|token|secret/i);
    const clipboard = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
    await user.click(screen.getByRole('button', { name: 'Скопировать конфигурацию' }));
    await waitFor(() => expect(clipboard).toHaveBeenCalledWith(config));
    expect(screen.getByRole('status')).toHaveTextContent('Конфигурация скопирована');
  });

  it('edits explicit rights without granting newly connected projects', async () => {
    views = [profile()]; const user = userEvent.setup(); const app = mount();
    await user.click(await screen.findByRole('button', { name: /Помощник/ }));
    expect(screen.getByRole('checkbox', { name: 'PaintIt' })).toBeChecked();
    const newId = 'fe017f43-e5fb-4681-a296-aa43ee44a83a';
    app.replaceProjects([project(personalId, 'Личное'), project(projectId, 'PaintIt'), project(newId, 'Новый проект')]);
    expect(screen.getByRole('checkbox', { name: 'Новый проект' })).not.toBeChecked();
    await user.click(screen.getByRole('checkbox', { name: 'Создавать и изменять задачи' }));
    await user.click(screen.getByRole('button', { name: 'Сохранить доступ' }));
    await waitFor(() => expect(api.updateAgentProfile).toHaveBeenCalledWith(expect.objectContaining({ profile_id: profileId, expected_etag: 'profile-one', project_ids: [projectId], write: true, project_context: false })));
    await screen.findByText('Настройки доступа сохранены.');
    await user.click(screen.getByRole('button', { name: 'Отключить доступ сейчас' }));
    await waitFor(() => expect(api.revokeAgentProfile).toHaveBeenCalledWith(expect.objectContaining({ profile_id: profileId, expected_etag: 'profile-two' })));
    await screen.findByText('Доступ отключён. Новые запросы этого профиля запрещены.');
    expect(screen.getByRole('checkbox', { name: 'Доступ включён' })).not.toBeChecked();
  });

  it('saves automatic access as an explicit opt-in and preserves selected projects when disabled', async () => {
    const user = userEvent.setup(); mount();
    const automatic = screen.getByRole('checkbox', { name: 'Автоматически разрешать новые пространства' });
    await user.type(screen.getByRole('textbox', { name: 'Название профиля' }), 'Новые проекты');
    await user.click(screen.getByRole('checkbox', { name: 'PaintIt' }));
    await user.click(automatic);
    expect(screen.getByRole('checkbox', { name: 'Личное' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Создавать и изменять задачи' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Передавать пути пространств и прикреплённых файлов' })).not.toBeChecked();
    expect(screen.getByText(/После сохранения новые подключённые пространства/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Создать профиль' }));
    await screen.findByText('Настройки доступа сохранены.');
    expect(api.createAgentProfile).toHaveBeenCalledWith(expect.objectContaining({ auto_add_projects: true, project_ids: [projectId], write: false, project_context: false }));
    expect(automatic).toBeChecked();
    await user.click(automatic);
    await user.click(screen.getByRole('button', { name: 'Сохранить доступ' }));
    await waitFor(() => expect(api.updateAgentProfile).toHaveBeenCalledWith(expect.objectContaining({ auto_add_projects: false, project_ids: [projectId], expected_etag: 'profile-one' })));
    await screen.findByText('Настройки доступа сохранены.');
    expect(automatic).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'PaintIt' })).toBeChecked();
  });

  it('loads the saved option per profile and defaults older profiles and new drafts to off', async () => {
    const automaticProfile = profile();
    automaticProfile.profile.auto_add_projects = true;
    const legacy = { ...profile(), profile: { ...profile().profile, id: 'legacy-profile', name: 'Старый профиль' } };
    Reflect.deleteProperty(legacy.profile, 'auto_add_projects');
    views = [automaticProfile, legacy];
    const user = userEvent.setup(); mount();
    await user.click(await screen.findByRole('button', { name: /Помощник/ }));
    const automatic = screen.getByRole('checkbox', { name: 'Автоматически разрешать новые пространства' });
    expect(automatic).toBeChecked();
    await user.click(screen.getByRole('button', { name: /Старый профиль/ }));
    expect(automatic).not.toBeChecked();
    await user.click(screen.getByRole('button', { name: /Помощник/ }));
    expect(automatic).toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Новый профиль' }));
    expect(automatic).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'PaintIt' })).not.toBeChecked();
  });

  it('keeps a failed edit and reuses its request ID; conflict reload is explicit', async () => {
    views = [profile()];
    api.updateAgentProfile.mockRejectedValueOnce({ code: 'IO_ERROR', message: 'Нет ответа', field_errors: {} });
    const user = userEvent.setup(); mount();
    await user.click(await screen.findByRole('button', { name: /Помощник/ }));
    const automatic = screen.getByRole('checkbox', { name: 'Автоматически разрешать новые пространства' });
    await user.click(automatic);
    const name = screen.getByRole('textbox', { name: 'Название профиля' });
    await user.clear(name); await user.type(name, 'Мой агент');
    await user.click(screen.getByRole('button', { name: 'Сохранить доступ' }));
    await screen.findByText('Нет ответа');
    expect(name).toHaveValue('Мой агент');
    expect(automatic).toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Сохранить доступ' }));
    await screen.findByText('Настройки доступа сохранены.');
    expect(api.updateAgentProfile.mock.calls[1][0].request_id).toBe(api.updateAgentProfile.mock.calls[0][0].request_id);
    expect(api.updateAgentProfile.mock.calls[1][0].auto_add_projects).toBe(true);
    api.updateAgentProfile.mockImplementationOnce(async () => { views[0].profile.name = 'Из другого окна'; views[0].profile.auto_add_projects = false; views[0].etag = 'remote-etag'; throw { code: 'CONFLICT', message: 'Настройки изменились', field_errors: {} }; });
    await user.clear(name); await user.type(name, 'Новый черновик');
    await user.click(screen.getByRole('button', { name: 'Сохранить доступ' }));
    await screen.findByText('Настройки изменились'); expect(name).toHaveValue('Новый черновик');
    expect(automatic).toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Загрузить текущие настройки' }));
    await waitFor(() => expect(name).toHaveValue('Из другого окна'));
    expect(automatic).not.toBeChecked();
  });

  it('shows activity metadata and labels the local check without claiming an external MCP connection', async () => {
    views = [{ ...profile(), last_used_at: date, last_error: 'CONFLICT' }];
    const user = userEvent.setup(); mount();
    await user.click(await screen.findByRole('button', { name: /Помощник/ }));
    expect(screen.getByText('CONFLICT')).toBeVisible();
    expect(screen.getByText(new Date(date).toLocaleString())).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Проверить локальную службу' }));
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Локальная служба 0.3.0 доступна'));
    expect(screen.getByRole('status')).toHaveTextContent('Подключение внешнего агента этой проверкой не проверяется');
  });
});
