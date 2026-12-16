import type { Task } from '../../../packages/contracts';

export const plannedDatesKey = 'pts.planned_dates';
export function plannedDates(task: Pick<Task, 'extensions' | 'planned_on'>): string[] {
  const values = task.extensions[plannedDatesKey];
  return Array.isArray(values) ? [...new Set(values.filter((day): day is string => typeof day === 'string'))].sort() : task.planned_on ? [task.planned_on] : [];
}
export function localDay(now = new Date()): string {
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
}
export function nearestPlannedDate(days: string[], today = localDay()): string | undefined {
  const sorted = [...days].sort();
  return sorted.find(day => day >= today) ?? sorted.at(-1);
}
export function formatDate(day: string): string {
  return /^\d{4}-\d{2}-\d{2}$/.test(day) ? day.split('-').reverse().join('.') : day;
}
export function plannedDatesLabel(days: string[], today?: string): string {
  const nearest = nearestPlannedDate(days, today);
  return nearest ? `${formatDate(nearest)}${days.length > 1 ? ` +${days.length - 1}` : ''}` : '';
}
