import { createRef } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { TaskView } from '../../../apps/desktop/src/bridge';
import { TaskCard, type TaskCardHandle } from '../../../apps/desktop/src/TaskCard';
import { TaskBadges } from '../../../apps/desktop/src/userTask';
import { cardPatch, rebaseDraft, taskDraft } from '../../../apps/desktop/src/cardDraft';

const api = vi.hoisted(() => ({ getTask: vi.fn(), patchTask: vi.fn() }));
vi.mock('../../../apps/desktop/src/bridge', async importOriginal => ({ ...await importOriginal<typeof import('../../../apps/desktop/src/bridge')>(), ...api }));
const stamp = '2026-12-01T10:00:00Z';
let stored: TaskView;
beforeEach(() => {
  vi.resetAllMocks(); vi.spyOn(window, 'scrollTo').mockImplementation(() => {});
  stored = { etag: 'initial', availability: 'available', committed: true, index_pending: false, task: { schema_version: 2, id: '43187c8d-e912-4e61-ac67-3fd247fc5dd7', project_id: 'cfef9fea-0514-4770-a1b1-d298d80c0246', parent_task_id: null, title: 'Проверить происхождение', description: '', outcome: '', status: 'todo', priority: 'none', planned_on: '2026-12-01', due: null, tags: [], checklist: [], file_links: [], source: null, created_at: stamp, updated_at: stamp, completed_at: null, deleted_at: null, revision: 1, extensions: { custom: 42, 'pts.planned_dates': ['2026-12-01', '2026-12-03'], 'pts.requires_user': true, 'pts.inactive': true } } };
  api.getTask.mockImplementation(async () => structuredClone(stored));
  api.patchTask.mockImplementation(async (base: TaskView, patch: object) => {
    stored = { ...base, etag: 'saved', task: { ...base.task, ...patch, revision: base.task.revision + 1 } };
    return structuredClone(stored);
  });
});
function mount(canWrite = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const navigationRef = createRef<TaskCardHandle>();
  render(<QueryClientProvider client={client}><TaskCard view={stored} views={[stored]} canWrite={canWrite} hasMore={false} loadingMore={false} loadMore={() => {}} onNavigate={vi.fn()} navigationRef={navigationRef} projectName="Проект" /></QueryClientProvider>);
  return navigationRef;
}

describe('agent origin', () => {
  it('displays independent user and agent badges and requires a literal true', () => {
    stored.task.extensions['pts.from_agent'] = true;
    const ui = render(<TaskBadges task={stored.task} />);
    expect(screen.getByRole('img', { name: 'Для пользователя' })).toBeVisible();
    expect(screen.getByRole('img', { name: 'Задача от агента' })).toBeVisible();
    ui.rerender(<TaskBadges task={{ extensions: { 'pts.from_agent': 'true' } }} />);
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
  });

  it('allows manual marking and clearing while preserving dates, category and other flags', async () => {
    const user = userEvent.setup(); const navigation = mount();
    const flag = screen.getByRole('checkbox', { name: 'Задача от агента' });
    expect(flag).not.toBeChecked();
    await user.click(flag);
    act(() => navigation.current!.requestLeave(vi.fn()));
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledOnce());
    expect(api.patchTask.mock.calls[0][1]).toEqual({ extensions: { ...stored.task.extensions, 'pts.from_agent': true } });
    expect(stored.task.extensions['pts.planned_dates']).toEqual(['2026-12-01', '2026-12-03']);
    await user.click(flag);
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Описание' }), { key: 'Enter', ctrlKey: true });
    await waitFor(() => expect(api.patchTask).toHaveBeenCalledTimes(2));
    expect(stored.task.extensions['pts.from_agent']).toBe(false);
    expect(stored.task.extensions['pts.requires_user']).toBe(true);
    expect(stored.task.extensions['pts.inactive']).toBe(true);
  });

  it('preserves new remote extensions when rebasing an origin-only edit', () => {
    const original = taskDraft(stored), draft = { ...original, fromAgent: true };
    const fresh = structuredClone(stored);
    fresh.task.extensions = { ...fresh.task.extensions, custom: 'new', 'pts.idea': false, 'remote.value': 17 };
    fresh.task.description = 'Новая версия';
    const patch = cardPatch(fresh, rebaseDraft(original, draft, fresh));
    expect(patch).toEqual({ extensions: { ...fresh.task.extensions, 'pts.from_agent': true } });
    expect(cardPatch(stored, { ...original, description: 'Правка' })).toEqual({ description: 'Правка' });
  });

  it('retains explicit selected-day semantics when shrinking or clearing a multi-date plan', () => {
    stored.task.extensions['pts.from_agent'] = true;
    const original = taskDraft(stored);
    for (const days of [['2026-12-03'], []]) {
      expect(cardPatch(stored, { ...original, plannedDates: days })).toEqual({
        planned_on: days[0] ?? null,
        extensions: { ...stored.task.extensions, 'pts.planned_dates': days },
      });
    }
  });

  it('does not allow changing the marker in a read-only card', () => {
    stored.task.extensions['pts.from_agent'] = true; mount(false);
    expect(screen.getByRole('checkbox', { name: 'Задача от агента' })).toBeDisabled();
    expect(api.patchTask).not.toHaveBeenCalled();
  });
});
