import { beforeEach, describe, expect, it, vi } from 'vitest';
const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: native.invoke, isTauri: () => true }));
import { adoptDatabaseContext, agentConfiguration, applyInstructions, bootstrap, changeDatabase, createTask, getDatabase, getInstructions, getInstructionsStatus, moveTaskToProject, previewInstructions, saveInstructions, type TaskView } from '../../../apps/desktop/src/bridge';
import { testBook } from './instructionTestFixtures';

beforeEach(() => { vi.resetAllMocks(); adoptDatabaseContext(undefined); native.invoke.mockResolvedValue({}); });
describe('database context at desktop boundary', () => {
  it('uses only v2 owner instruction methods with the database guard', async () => {
    adoptDatabaseContext('database-A');
    const intent = { kind: 'bulk' as const, global_etag: 'common' };
    const ticket = { project_id: 'proj', intent, template_etag: 'tpl', file_etag: null };
    const change = { project_id: 'proj', value: { scope: 'project' as const, mode: 'own' as const, own: testBook, protected: false }, expected_etag: 'tpl', source_global_etag: 'common', request_id: 'save' };
    await getInstructions('proj');
    await previewInstructions(testBook);
    await saveInstructions(change);
    await getInstructionsStatus('proj', intent);
    await applyInstructions({ ticket, request_id: 'publish' });
    expect(native.invoke.mock.calls).toEqual([
      ['tracker_request', { method: 'instructions.v2.get', params: { project_id: 'proj', expected_database: 'database-A' } }],
      ['tracker_request', { method: 'instructions.v2.preview', params: { book: testBook, expected_database: 'database-A' } }],
      ['tracker_request', { method: 'instructions.v2.save', params: { ...change, expected_database: 'database-A' } }],
      ['tracker_request', { method: 'instructions.v2.inspect', params: { project_id: 'proj', intent, expected_database: 'database-A' } }],
      ['tracker_request', { method: 'instructions.v2.publish', params: { ticket, request_id: 'publish', expected_database: 'database-A' } }],
    ]);
  });
  it('moves using the saved task etag and active database guard', async () => {
    adoptDatabaseContext('database-A');
    const source = { task: { project_id: 'source', id: 'root' }, etag: 'saved-etag' } as TaskView;
    await moveTaskToProject(source, 'target', 'request');
    expect(native.invoke).toHaveBeenCalledExactlyOnceWith('tracker_request', {
      method: 'tasks.move', params: { project_id: 'source', task_id: 'root', target_project_id: 'target', expected_etag: 'saved-etag', request_id: 'request', expected_database: 'database-A' },
    });
  });
  it('keeps the adopted context on reads and writes until an explicit switch, even when polling observes another database', async () => {
    adoptDatabaseContext('database-A'); native.invoke.mockResolvedValueOnce({ context: 'database-B' });
    await getDatabase(); expect(native.invoke).toHaveBeenLastCalledWith('tracker_request', { method: 'database.get', params: {} });
    await createTask('project', 'Title', 'request');
    expect(native.invoke).toHaveBeenLastCalledWith('tracker_request', { method: 'tasks.create', params: { project_id: 'project', title: 'Title', request_id: 'request', expected_database: 'database-A' } });
    await bootstrap(); expect(native.invoke).toHaveBeenLastCalledWith('tracker_bootstrap', { expectedDatabase: 'database-A' });
    await agentConfiguration('profile'); expect(native.invoke).toHaveBeenLastCalledWith('agent_configuration', { profileId: 'profile', expectedDatabase: 'database-A' });
    adoptDatabaseContext('database-B'); await createTask('project', 'Title', 'other');
    expect(native.invoke.mock.lastCall?.[1].params.expected_database).toBe('database-B');
  });
  it('passes the prior context for idempotent database operations and supports initial recovery without a context', async () => {
    await changeDatabase('open', '/tmp/recovery.sqlite3', 'first');
    expect(native.invoke.mock.lastCall?.[1].params).toEqual({ path: '/tmp/recovery.sqlite3', request_id: 'first' });
    adoptDatabaseContext('database-A'); await changeDatabase('create', '/tmp/new.sqlite3', 'retry');
    expect(native.invoke.mock.lastCall?.[1].params).toEqual({ path: '/tmp/new.sqlite3', request_id: 'retry', expected_database: 'database-A' });
  });
});
