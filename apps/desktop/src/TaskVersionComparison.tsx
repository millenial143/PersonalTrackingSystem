import { taskDraft, type CardDraft } from './cardDraft';
import type { TaskView } from './bridge';
import { formatDate } from './plannedDates';
import { activityNames } from './taskActivity';
import styles from './App.module.css';

const statuses: Record<CardDraft['status'], string> = {
  todo: 'Нужно сделать', doing: 'В работе', waiting: 'Ожидание', done: 'Готово', canceled: 'Отменено',
};
const weekdays = ['Пн', 'Вт', 'Ср', 'Чт', 'Пт', 'Сб', 'Вс'];

export function TaskVersionComparison({ base, draft, remote, views }: {
  base: TaskView; draft: CardDraft; remote: TaskView; views: TaskView[];
}) {
  const formatters: { [K in keyof CardDraft]: { label: string; format: (value: CardDraft[K]) => string } } = {
    title: { label: 'Название', format: value => value },
    description: { label: 'Описание', format: value => value },
    outcome: { label: 'Итог', format: value => value },
    forUser: { label: 'Для пользователя', format: value => value ? 'Да' : 'Нет' },
    fromAgent: { label: 'От агента', format: value => value ? 'Да' : 'Нет' },
    activity: { label: 'Категория', format: value => activityNames[value] },
    parentId: { label: 'Родительская задача', format: value =>
      value ? views.find(view => view.task.id === value)?.task.title ?? value : '' },
    plannedDates: { label: 'Плановые даты', format: values => [...new Set(values)].sort().map(formatDate).join(', ') },
    due: { label: 'Дедлайн', format: value => {
      if (!value) return '';
      if (value.kind === 'date') return formatDate(value.date);
      const formatted = new Date(value.at).toLocaleString('ru-RU', {
        timeZone: value.timezone, day: '2-digit', month: '2-digit', year: 'numeric',
        hour: '2-digit', minute: '2-digit', second: '2-digit',
      });
      return `${formatted} (${value.timezone})`;
    } },
    recurrence: { label: 'Повторение', format: value => {
      if (!value) return '';
      const interval = value.kind === 'interval'
        ? `Интервал: ${value.every_days} дн.`
        : [...new Set(value.weekdays)].sort().map(day => weekdays[day - 1] ?? day).join(', ');
      return `${interval} · с ${formatDate(value.start_on)} (${value.timezone})`;
    } },
    status: { label: 'Статус', format: value => statuses[value] },
  };
  const initial = taskDraft(base);
  const updated = taskDraft(remote);
  function compare<K extends keyof CardDraft>(key: K) {
    const { label, format } = formatters[key];
    const mine = format(draft[key]), theirs = format(updated[key]);
    if (key === 'parentId' ? draft.parentId === updated.parentId : mine === theirs) return [];
    const sameParentNames = key === 'parentId' && mine === theirs;
    return [{
      key, label, mine: sameParentNames ? `${mine} · ${draft.parentId}` : mine,
      theirs: sameParentNames ? `${theirs} · ${updated.parentId}` : theirs,
      remoteOnly: key === 'parentId' ? initial.parentId === draft.parentId : format(initial[key]) === mine,
    }];
  }
  const differences = (Object.keys(formatters) as (keyof CardDraft)[]).flatMap(compare);
  if (!differences.length) return <p>Поля карточки совпадают.</p>;

  return <table className={styles.conflictComparison} aria-label="Различия версий">
    <thead><tr><th scope="col">Поле</th><th scope="col">У вас</th><th scope="col">Обновлённая версия</th></tr></thead>
    <tbody>{differences.map(({ key, label, mine, theirs, remoteOnly }) => <tr key={key}>
      <th scope="row">{label}</th>
      <td><div className={styles.conflictValue}>{mine || 'Не заполнено'}</div></td>
      <td><div className={styles.conflictValue}>{theirs || 'Не заполнено'}</div>
        {remoteOnly && <small>Это изменение сохранится в любом случае.</small>}
      </td>
    </tr>)}</tbody>
  </table>;
}
