import { invoke, isTauri } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import type { AccessCreate, AccessList, AccessRevoke, AccessUpdate, ApiError, CreateTask, DatabaseInfo, Dashboard, DashboardQuery, InstructionBook, InstructionInspection, InstructionIntent, InstructionPreview, InstructionSettingsV2, PublishInstructionsV2, SaveInstructionsV2, ReorderTask, TaskOrderResult, TaskPatch, ProfileView, ProjectsListResult, ProjectView, TasksListResult, TaskView } from '../../../packages/contracts';

export type { ApiError, ProjectView, TaskView } from '../../../packages/contracts';
export const isDesktop = isTauri();

export function normalizeError(cause: unknown): ApiError {
  if (cause && typeof cause === 'object' && 'code' in cause && 'message' in cause) return cause as ApiError;
  return { code: 'INTEGRATION_UNAVAILABLE', message: cause instanceof Error ? cause.message : String(cause), field_errors: {}, retryable: true, request_id: null, current: null };
}

let databaseContext: string | undefined;
/** Adopt only after initial load or an explicit workspace switch, never on a poll. */
export function adoptDatabaseContext(context: string | undefined) { databaseContext = context; }
async function request<T>(method: string, params: Record<string, unknown>, guarded = true): Promise<T> {
  try { return await invoke<T>('tracker_request', { method, params: { ...params, ...(guarded && databaseContext ? { expected_database: databaseContext } : {}) } }); }
  catch (error) { throw normalizeError(error); }
}

export async function bootstrap(): Promise<ProjectsListResult> {
  try { return await invoke<ProjectsListResult>('tracker_bootstrap', { expectedDatabase: databaseContext ?? null }); }
  catch (error) { throw normalizeError(error); }
}

export function connectProject(path: string, requestId: string): Promise<ProjectView> {
  return request('projects.connect', { path, request_id: requestId });
}
export function chooseProjectFolder(): Promise<string | null> { return invoke('choose_project_folder'); }
export function desktopTrayAvailable(): Promise<boolean> { return invoke<boolean>('desktop_tray_available').catch(() => false); }
export function setTrayExitReady(ready: boolean): Promise<void> { return invoke('set_tray_exit_ready', { ready }); }
export function hideMainToTray(): Promise<void> { return invoke('hide_main_to_tray'); }
export function takeTrayQuitRequest(): Promise<boolean> { return invoke('take_tray_quit_request'); }
export type ProjectActivation = { id: string; project_id: string; expires_in_ms: number };
export function listenProjectActivation(handler: () => void): Promise<() => void> {
  return getCurrentWebview().listen('pts-project-activation', handler);
}
export function claimProjectActivation(database: string): Promise<ProjectActivation | null> {
  return invoke('project_activation', { action: 'claim', params: { database } });
}
export function validateProjectActivation(database: string, id: string): Promise<boolean> {
  return invoke('project_activation', { action: 'validate', params: { database, id } });
}
export function finishProjectActivation(database: string, id: string, opened: boolean): Promise<string> {
  return invoke('project_activation', { action: 'finish', params: { database, id, opened } });
}
export async function openProjectFolder(projectId: string): Promise<void> {
  try { await invoke('open_project_folder', { projectId, expectedDatabase: databaseContext ?? null }); }
  catch (error) { throw normalizeError(error); }
}
export async function openProjectTerminal(projectId: string): Promise<void> {
  try { await invoke('open_project_terminal', { projectId, expectedDatabase: databaseContext ?? null }); }
  catch (error) { throw normalizeError(error); }
}
export async function runProjectTerminalAction(projectId: string, command: string, keepOpen: boolean): Promise<void> {
  try { await invoke('open_project_terminal', { projectId, command, keepOpen, expectedDatabase: databaseContext ?? null }); }
  catch (error) { throw normalizeError(error); }
}
export type ProjectDropEvent = { type: 'leave' } | { type: 'enter' | 'over' | 'drop'; x: number; y: number; paths?: string[] };
/** Native paths only; DOM File objects never supply trusted local paths. */
export async function listenProjectDrop(handler: (event: ProjectDropEvent) => void, onError: (error: unknown) => void): Promise<() => void> {
  if (!isDesktop) return () => {};
  let active = true;
  let queue = Promise.resolve();
  const stop = await getCurrentWebview().onDragDropEvent(({ payload }) => {
    queue = queue.then(async () => {
      if (!active) return;
      if (payload.type === 'leave') { handler({ type: 'leave' }); return; }
      // Linux/GTK in the pinned Wry 0.57.4 passes widget logical coordinates
      // unchanged through Tauri, despite its PhysicalPosition type. Dividing by
      // GDK scale here would misplace the drop target on HiDPI displays.
      handler({ type: payload.type, x: payload.position.x, y: payload.position.y, ...('paths' in payload ? { paths: payload.paths } : {}) });
    }).catch(error => { if (active) onError(error); });
  });
  return () => { active = false; stop(); };
}
export function getDatabase(): Promise<DatabaseInfo> { return request('database.get', {}, false); }
export async function syncRequest<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  if (!databaseContext) throw normalizeError(new Error('База ещё не открыта'));
  try { return await invoke<T>('sync_request', { expectedDatabase: databaseContext, method, params }); }
  catch (error) { throw normalizeError(error); }
}
export function chooseDatabaseFile(mode: 'create' | 'open' | 'export' | 'server-backup'): Promise<string | null> { return invoke('choose_database_file', { mode }); }
export function chooseDiaryTranscript(): Promise<string | null> { return invoke('choose_diary_transcript'); }
export function changeDatabase(mode: 'create' | 'open' | 'export', path: string, requestId: string): Promise<DatabaseInfo> { return request(`database.${mode}`, { path, request_id: requestId }); }
export type InstructionSaveRequest = SaveInstructionsV2;
export type InstructionPublishRequest = PublishInstructionsV2;
export function getInstructions(projectId?: string): Promise<InstructionSettingsV2> { return request('instructions.v2.get', { ...(projectId ? { project_id: projectId } : {}) }); }
export function previewInstructions(book: InstructionBook): Promise<InstructionPreview> { return request('instructions.v2.preview', { book }); }
export function saveInstructions(params: InstructionSaveRequest): Promise<InstructionSettingsV2> { return request('instructions.v2.save', params); }
export function getInstructionsStatus(projectId: string, intent: InstructionIntent = { kind: 'direct' }): Promise<InstructionInspection> { return request('instructions.v2.inspect', { project_id: projectId, intent }); }
export function applyInstructions(params: InstructionPublishRequest): Promise<InstructionInspection> { return request('instructions.v2.publish', params); }
export function getDashboard(query: DashboardQuery): Promise<Dashboard> { return request('dashboard.get', query); }
export function listTasks(projectId: string, cursor?: string): Promise<TasksListResult> {
  return request('tasks.list', { project_id: projectId, include_done: true, limit: 100, ...(cursor ? { cursor } : {}) });
}
export function createTask(projectId: string, title: string, requestId: string, fields?: Omit<CreateTask, 'project_id' | 'title' | 'request_id'>): Promise<TaskView> {
  return request('tasks.create', { ...fields, project_id: projectId, title, request_id: requestId });
}
export function getTask(projectId: string, taskId: string): Promise<TaskView> {
  return request('tasks.get', { project_id: projectId, task_id: taskId });
}
export function patchTask(view: TaskView, patch: TaskPatch, requestId: string): Promise<TaskView> {
  return request('tasks.update', { project_id: view.task.project_id, task_id: view.task.id, expected_etag: view.etag, patch, request_id: requestId });
}
export function moveTaskToProject(view: TaskView, targetProjectId: string, requestId: string): Promise<TaskView> {
  return request('tasks.move', { project_id: view.task.project_id, task_id: view.task.id, target_project_id: targetProjectId, expected_etag: view.etag, request_id: requestId });
}
export function deleteTask(view: TaskView, requestId: string): Promise<TaskView> {
  return request('tasks.delete', { project_id: view.task.project_id, task_id: view.task.id, expected_etag: view.etag, request_id: requestId });
}
export function reorderTask(params: ReorderTask): Promise<TaskOrderResult> {
  return request('tasks.reorder', params);
}
export function updateTask(view: TaskView, done: boolean, requestId: string): Promise<TaskView> {
  return request('tasks.update', { project_id: view.task.project_id, task_id: view.task.id, expected_etag: view.etag, patch: { status: done ? 'done' : 'todo' }, request_id: requestId });
}

export function listAgentProfiles(): Promise<AccessList> { return request('access.list', {}); }
export function createAgentProfile(params: AccessCreate): Promise<ProfileView> { return request('access.create', params); }
export function updateAgentProfile(params: AccessUpdate): Promise<ProfileView> { return request('access.update', params); }
export function revokeAgentProfile(params: AccessRevoke): Promise<ProfileView> { return request('access.revoke', params); }
export function agentConfiguration(profileId: string): Promise<string> { return invoke('agent_configuration', { profileId, expectedDatabase: databaseContext ?? null }); }
export function testAgentService(): Promise<{ service_version: string }> { return invoke('agent_test_service'); }
