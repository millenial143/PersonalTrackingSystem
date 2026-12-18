import { render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { TaskView } from './bridge';
import { completedNewestFirst, TaskList } from './TaskList';
import { TaskDragProvider } from './TaskDrag';

function task(id: string, completed: string): TaskView {
  return { etag: id, availability: 'available', committed: true, index_pending: false, task: { id, title: id, project_id: 'project', schema_version: 2, parent_task_id: null, description: '', outcome: 'Готово', status: 'done', priority: 'none', planned_on: null, due: null, tags: [], checklist: [], file_links: [], source: null, extensions: {}, created_at: '2026-01-01T00:00:00Z', updated_at: completed, completed_at: completed, deleted_at: null, revision: 1 } };
}
describe('completed task dates', () => {
  it('uses the historical updated day only for completed tasks without a completion timestamp', () => {
    const historical = task('Старая отменённая', '2026-11-30T10:00:00Z');
    historical.task.status = 'canceled'; historical.task.completed_at = null;
    const active = task('Снова открытая', '2026-12-01T10:00:00Z'); active.task.status = 'todo';
    render(<TaskDragProvider disabled={false} onDrop={vi.fn()}><TaskList views={[historical, active]} startNumber={1} label="Задачи" disabled={false} openingDisabled={false} orderEtag="order" onOpen={vi.fn()} onMove={vi.fn()} /></TaskDragProvider>);
    const rows = within(screen.getByRole('list', { name: 'Задачи' })).getAllByRole('listitem');
    expect(within(rows[0]).getByLabelText('Дата завершения')).toHaveTextContent('30.11.2026');
    expect(within(rows[1]).queryByLabelText('Дата завершения')).not.toBeInTheDocument();
  });
  it('orders by actual completion time, displays just the day and disallows manual drag', () => {
    const earlier = task('Раньше', '2026-12-01T08:30:00Z'), later = task('Позже', '2026-12-01T09:00:00Z');
    const onDrop = vi.fn();
    render(<TaskDragProvider disabled={false} onDrop={onDrop}><TaskList views={completedNewestFirst([earlier, later])} startNumber={1} label="Завершённые" disabled={false} openingDisabled={false} orderEtag="order" onOpen={vi.fn()} onMove={vi.fn()} /></TaskDragProvider>);
    const rows = within(screen.getByRole('list', { name: 'Завершённые' })).getAllByRole('listitem');
    expect(rows[0]).toHaveTextContent('Позже');
    expect(rows[1]).toHaveTextContent('Раньше');
    for (const row of rows) {
      expect(row).toHaveAttribute('draggable', 'false');
      expect(within(row).getByLabelText('Дата завершения')).toHaveTextContent('01.12.2026');
      expect(within(row).getByLabelText('Дата завершения')).not.toHaveTextContent('09:00');
      expect(within(row).getByRole('button', { name: /^(Позже|Раньше)$/ })).not.toHaveAttribute('aria-keyshortcuts');
    }
  });
});
