import type { Task } from '../../../packages/contracts';

export type TaskActivity = 'active' | 'inactive' | 'idea';
export const activityNames: Record<TaskActivity, string> = { active: 'Активная', inactive: 'Неактивная', idea: 'Идея' };

export function isInactive(task: Pick<Task, 'extensions'>): boolean {
  return (Object.hasOwn(task.extensions, 'pts.inactive') ? task.extensions['pts.inactive'] : task.extensions['ltt.inactive']) === true;
}

export function isIdea(task: Pick<Task, 'extensions'>): boolean {
  return task.extensions['pts.idea'] === true;
}

export function taskActivity(task: Pick<Task, 'extensions'>): TaskActivity {
  return isIdea(task) ? 'idea' : isInactive(task) ? 'inactive' : 'active';
}

export function taskCategory(task: Task): TaskActivity | 'completed' {
  if (task.status === 'done' || task.status === 'canceled') return 'completed';
  return taskActivity(task);
}
