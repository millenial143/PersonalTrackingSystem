import type { Task } from '../../../packages/contracts';
import { UserRound } from 'lucide-react';
import styles from './App.module.css';
import { Tooltip } from './Tooltip';

export function requiresUser(task: Pick<Task, 'extensions'>): boolean {
  return (Object.hasOwn(task.extensions, 'pts.requires_user') ? task.extensions['pts.requires_user'] : task.extensions['ltt.requires_user']) === true;
}

export function UserTaskBadge({ task }: { task: Pick<Task, 'extensions'> }) {
  return requiresUser(task) ? <Tooltip content="Для пользователя"><span className={styles.userTaskBadge} role="img" aria-label="Для пользователя" tabIndex={-1}><UserRound size={12} aria-hidden="true" /></span></Tooltip> : null;
}
