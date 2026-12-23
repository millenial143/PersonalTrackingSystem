import { useEffect, useState } from 'react';
import type { Task } from '../../../packages/contracts';

export const recurrenceKey = 'pts.recurrence';
export const occurrenceKey = 'pts.recurrence_occurrence';
export const maxRepeatDays = 3650;

type Schedule = { start_on: string; timezone: string };
export type Recurrence = Schedule & ({ kind: 'interval'; every_days: number } | { kind: 'weekdays'; weekdays: number[] });
type RecurrenceOccurrence = { series_id: string; scheduled_on: string };
type Extensions = Pick<Task, 'extensions'>;

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null;
}

export function recurrenceRule(task: Extensions): Recurrence | null {
  const value = record(task.extensions[recurrenceKey]);
  if (!value || typeof value.start_on !== 'string' || typeof value.timezone !== 'string') return null;
  const { start_on, timezone } = value;
  if (value.kind === 'interval' && typeof value.every_days === 'number') return { kind: 'interval', every_days: value.every_days, start_on, timezone };
  if (value.kind === 'weekdays' && Array.isArray(value.weekdays)) return { kind: 'weekdays', weekdays: value.weekdays, start_on, timezone };
  return null;
}

function canonicalUuid(value: string): string | null {
  let id = value.toLowerCase();
  if (id.length === 32 && /^[0-9a-f]{32}$/.test(id)) {
    return id.replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, '$1-$2-$3-$4-$5');
  }
  if (id.startsWith('urn:uuid:')) id = id.slice('urn:uuid:'.length);
  else if (id.startsWith('{') && id.endsWith('}')) id = id.slice(1, -1);
  return id.length === 36 && /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(id) ? id : null;
}

export function recurrenceOccurrence(task: Extensions): RecurrenceOccurrence | null {
  const value = record(task.extensions[occurrenceKey]);
  if (!value || typeof value.series_id !== 'string' || typeof value.scheduled_on !== 'string') return null;
  const seriesId = canonicalUuid(value.series_id);
  return seriesId ? { series_id: seriesId, scheduled_on: value.scheduled_on } : null;
}

export function calendarDay(now: Date, timezone: string): string {
  const parts = new Intl.DateTimeFormat('en-CA', { timeZone: timezone, year: 'numeric', month: '2-digit', day: '2-digit' }).formatToParts(now);
  return ['year', 'month', 'day'].map(part => parts.find(item => item.type === part)?.value).join('-');
}

export function futureRecurrence(task: Pick<Task, 'extensions' | 'planned_on'>, now: Date): boolean {
  const rule = recurrenceRule(task);
  if (!rule || !task.planned_on) return false;
  try { return task.planned_on > calendarDay(now, rule.timezone); }
  catch { return false; }
}

export function useCalendarClock(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    let timer: number;
    function refresh() {
      window.clearTimeout(timer);
      setNow(new Date());
      timer = window.setTimeout(refresh, 60000 - Date.now() % 60000);
    }
    refresh();
    window.addEventListener('focus', refresh);
    return () => { window.clearTimeout(timer); window.removeEventListener('focus', refresh); };
  }, []);
  return now;
}
