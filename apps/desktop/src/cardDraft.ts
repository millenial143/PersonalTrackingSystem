import type { TaskPatch } from '../../../packages/contracts';
import type { TaskView } from './bridge';
import { fromAgent, requiresUser } from './userTask';
import { taskActivity, type TaskActivity } from './taskActivity';
import { recurrenceKey, recurrenceOccurrence, recurrenceRule, type Recurrence } from './recurrence';
import { plannedDates, plannedDatesKey } from './plannedDates';

export type CardDraft = {
  title: string; description: string; outcome: string; forUser: boolean; fromAgent: boolean; activity: TaskActivity;
  parentId: string; plannedDates: string[]; recurrence: Recurrence | null; due: TaskView['task']['due']; status: TaskView['task']['status'];
};
export function taskDraft(view: TaskView): CardDraft {
  const task = view.task;
  return { title: task.title, description: task.description, outcome: task.outcome ?? '', forUser: requiresUser(task), fromAgent: fromAgent(task), activity: taskActivity(task), parentId: task.parent_task_id ?? '', plannedDates: plannedDates(task), recurrence: recurrenceRule(task), due: task.due, status: task.status };
}
const same = (left: unknown, right: unknown) => JSON.stringify(left) === JSON.stringify(right);
export function cardPatch(base: TaskView, draft: CardDraft): TaskPatch {
  const original = taskDraft(base), patch: TaskPatch = {};
  if (draft.title !== original.title) patch.title = draft.title;
  if (draft.description !== original.description) patch.description = draft.description;
  if (draft.outcome !== original.outcome) patch.outcome = draft.outcome;
  if (draft.parentId !== original.parentId) patch.parent_task_id = draft.parentId || null;
  const recurrenceChanged = !same(draft.recurrence, original.recurrence);
  const planningChanged = !draft.recurrence && !same(draft.plannedDates, original.plannedDates);
  if (planningChanged) patch.planned_on = draft.plannedDates[0] ?? null;
  if (!same(draft.due, original.due)) patch.due = draft.due;
  if (draft.status !== original.status) patch.status = draft.status;
  if (recurrenceChanged || draft.fromAgent !== original.fromAgent || draft.forUser !== original.forUser || draft.activity !== original.activity || (planningChanged && (draft.plannedDates.length > 1 || Object.hasOwn(base.task.extensions, plannedDatesKey)))) {
    patch.extensions = { ...base.task.extensions };
    if (recurrenceChanged) {
      if (draft.recurrence) {
        patch.extensions[recurrenceKey] = draft.recurrence;
        delete patch.extensions[plannedDatesKey];
      } else delete patch.extensions[recurrenceKey];
    }
    if (draft.fromAgent !== original.fromAgent) patch.extensions['pts.from_agent'] = draft.fromAgent;
    if (planningChanged) {
      if (draft.plannedDates.length > 1 || Object.hasOwn(base.task.extensions, plannedDatesKey)) patch.extensions[plannedDatesKey] = draft.plannedDates;
      else delete patch.extensions[plannedDatesKey];
    }
    if (draft.forUser !== original.forUser) {
      patch.extensions['pts.requires_user'] = draft.forUser;
      if (Object.hasOwn(patch.extensions, 'ltt.requires_user')) patch.extensions['ltt.requires_user'] = draft.forUser;
    }
    if (draft.activity !== original.activity) {
      patch.extensions['pts.idea'] = draft.activity === 'idea';
      patch.extensions['pts.inactive'] = draft.activity === 'inactive';
      if (Object.hasOwn(patch.extensions, 'ltt.inactive')) patch.extensions['ltt.inactive'] = draft.activity === 'inactive';
    }
  }
  return patch;
}
export function validCardDraft(draft: CardDraft): boolean {
  return draft.title.trim().length > 0 && Array.from(draft.title).length <= 300 && new TextEncoder().encode(draft.description).length <= 65536 && new TextEncoder().encode(draft.outcome).length <= 65536;
}
/** Keep only fields edited since the comparison draft; adopt every other fresh field. */
export function rebaseDraft(comparison: CardDraft, draft: CardDraft, fresh: TaskView): CardDraft {
  const result = taskDraft(fresh);
  for (const key of Object.keys(result) as (keyof CardDraft)[]) {
    if (!same(draft[key], comparison[key])) Object.assign(result, { [key]: draft[key] });
  }
  return result;
}
export function nextTaskTitle(views: TaskView[]): string {
  const highest = views.reduce((maximum, view) => {
    if (recurrenceOccurrence(view.task)) return maximum;
    const match = /^Задача (\d+)$/.exec(view.task.title);
    return match ? Math.max(maximum, Number(match[1])) : maximum;
  }, 0);
  return `Задача ${highest + 1}`;
}
