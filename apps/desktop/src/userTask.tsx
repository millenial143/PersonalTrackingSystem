import type { Task } from '../../../packages/contracts';
import { Bot, Repeat, UserRound } from 'lucide-react';
import styles from './App.module.css';
import { recurrenceKey } from './recurrence';
import { Tooltip } from './Tooltip';

export function requiresUser(task: Pick<Task, 'extensions'>): boolean {
  return (Object.hasOwn(task.extensions, 'pts.requires_user') ? task.extensions['pts.requires_user'] : task.extensions['ltt.requires_user']) === true;
}

export function UserTaskBadge({ task }: { task: Pick<Task, 'extensions'> }) {
  return requiresUser(task) ? <Tooltip content="Для пользователя"><span className={styles.userTaskBadge} role="img" aria-label="Для пользователя" tabIndex={-1}><UserRound size={15} aria-hidden="true" /></span></Tooltip> : null;
}

export function fromAgent(task: Pick<Task, 'extensions'>): boolean {
  return task.extensions['pts.from_agent'] === true;
}
export function TaskBadges({ task }: { task: Pick<Task, 'extensions'> }) {
  return <><UserTaskBadge task={task} />{fromAgent(task) && <Tooltip content="Задача от агента"><span className={styles.userTaskBadge} role="img" aria-label="Задача от агента" tabIndex={-1}><Bot size={15} aria-hidden="true" /></span></Tooltip>}{Boolean(task.extensions[recurrenceKey]) && <Tooltip content="Повторяющаяся задача"><span className={styles.userTaskBadge} role="img" aria-label="Повторяющаяся задача" tabIndex={-1}><Repeat size={15} aria-hidden="true" /></span></Tooltip>}</>;
}
