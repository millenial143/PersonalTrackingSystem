import { useState } from 'react';
import { Repeat } from 'lucide-react';
import { calendarDay, maxRepeatDays, type Recurrence } from './recurrence';
import { formatDate } from './plannedDates';
import styles from './App.module.css';

const weekdays = ['Понедельник', 'Вторник', 'Среда', 'Четверг', 'Пятница', 'Суббота', 'Воскресенье'];

export function RecurrenceSettings({ rule, timezone, now, planned, disabled, onChange }: {
  rule: Recurrence | null; timezone: string; now: Date; planned?: string; disabled: boolean; onChange: (rule: Recurrence | null) => void;
}) {
  const today = calendarDay(now, timezone);
  function changeKind(kind: string) {
    const start_on = rule?.start_on ?? (planned && planned > today ? planned : today);
    const schedule = { start_on, timezone: rule?.timezone ?? timezone };
    if (kind === 'interval') onChange({ ...schedule, kind, every_days: 1 });
    else if (kind === 'weekdays') {
      const weekday = new Date(`${start_on}T00:00:00Z`).getUTCDay() || 7;
      onChange({ ...schedule, kind, weekdays: [weekday] });
    } else onChange(null);
  }
  return <div className={styles.taskDeadline}>
    <label htmlFor="card-recurrence" className={styles.repeatLabel}><Repeat size={15} aria-hidden="true" />Повторение</label>
    <select id="card-recurrence" className={styles.agentInput} value={rule?.kind ?? 'off'} disabled={disabled} onChange={event => changeKind(event.target.value)}>
      <option value="off">Без повтора</option>
      <option value="interval">Через заданное число дней</option>
      <option value="weekdays">По дням недели</option>
    </select>
  </div>;
}

export function RecurrenceDetails({ rule, disabled, onChange }: {
  rule: Recurrence; disabled: boolean; onChange: (rule: Recurrence) => void;
}) {
  const [intervalInput, setIntervalInput] = useState<string | null>(null);
  return <div className={styles.recurrenceSettings}>
    {rule.kind === 'interval' && <div className={styles.taskDeadline}>
      <label htmlFor="card-repeat-days">Интервал в днях</label>
      <input id="card-repeat-days" type="number" min={1} max={maxRepeatDays} step={1} className={styles.agentInput}
        value={intervalInput ?? rule.every_days} disabled={disabled} onBlur={() => setIntervalInput(null)} onChange={event => {
          const days = event.target.valueAsNumber;
          if (Number.isInteger(days) && days >= 1 && days <= maxRepeatDays) {
            setIntervalInput(null);
            onChange({ ...rule, every_days: days });
          } else setIntervalInput(event.target.value);
        }} onKeyDown={event => { if (event.key === 'Enter' && intervalInput !== null) event.preventDefault(); }} />
    </div>}
    {rule.kind === 'weekdays' && <fieldset className={styles.repeatWeekdays} disabled={disabled}>
      <legend>Дни недели</legend>
      {weekdays.map((label, index) => {
        const day = index + 1;
        const checked = rule.weekdays.includes(day);
        return <label key={day} title={label}>
          <input type="checkbox" aria-label={label} checked={checked} disabled={checked && rule.weekdays.length === 1} onChange={() => {
            const next = checked ? rule.weekdays.filter(value => value !== day) : [...rule.weekdays, day].sort((a, b) => a - b);
            onChange({ ...rule, weekdays: next });
          }} />{label.slice(0, 2)}
        </label>;
      })}
    </fieldset>}
    <div className={styles.taskDeadline}>
      <label htmlFor="card-repeat-start">Начало повторения</label>
      <input id="card-repeat-start" type="date" min="0001-01-01" max="9999-12-31" className={styles.agentInput} value={rule.start_on} disabled={disabled} onChange={event => {
        if (/^\d{4}-\d{2}-\d{2}$/.test(event.target.value) && event.target.validity.valid) onChange({ ...rule, start_on: event.target.value });
      }} />
      <p className={styles.agentHint}>{rule.timezone}</p>
    </div>
  </div>;
}

export function NextRecurrenceDate({ day }: { day?: string }) {
  return <div className={styles.taskDeadline}>
    <div>Следующее повторение</div>
    {day ? <time dateTime={day}>{formatDate(day)}</time> : <p className={styles.agentHint}>Дата появится после сохранения расписания</p>}
  </div>;
}
