import { useState } from 'react';
import { CardPopover } from './CardPopover';
import { calendarDay, maxRepeatDays, type Recurrence } from './recurrence';
import { formatDate } from './plannedDates';
import styles from './App.module.css';
import popup from './RecurrencePopover.module.css';

const weekdays = ['Понедельник', 'Вторник', 'Среда', 'Четверг', 'Пятница', 'Суббота', 'Воскресенье'];

function scheduleLabel(rule: Recurrence | null) {
  if (!rule) return 'Без повтора';
  if (rule.kind === 'weekdays') return rule.weekdays.map(day => weekdays[day - 1]?.slice(0, 2)).filter(Boolean).join(', ') || 'По дням недели';
  if (rule.every_days === 1) return 'Каждый день';
  const unit = new Intl.PluralRules('ru').select(rule.every_days);
  if (unit === 'one') return `Раз в ${rule.every_days} день`;
  return `Каждые ${rule.every_days} ${unit === 'few' ? 'дня' : 'дней'}`;
}

type RecurrenceSettingsProps = {
  rule: Recurrence | null; timezone: string; now: Date; planned?: string; disabled: boolean; onChange: (rule: Recurrence | null) => void;
};

export function RecurrenceSettings(props: RecurrenceSettingsProps) {
  return <div className={styles.taskDeadline}>
    <label htmlFor="card-recurrence">Повторение</label>
    <CardPopover id="card-recurrence" label="Повторение" value={scheduleLabel(props.rule)} disabled={props.disabled}>
      {close => <RecurrenceDraft {...props} close={close} />}
    </CardPopover>
  </div>;
}

function RecurrenceDraft({ rule, timezone, now, planned, disabled, onChange, close }: RecurrenceSettingsProps & { close: () => void }) {
  const today = calendarDay(now, timezone);
  const [kind, setKind] = useState<Recurrence['kind'] | 'off'>(rule?.kind ?? 'off');
  const [start, setStart] = useState(rule?.start_on ?? (planned && planned > today ? planned : today));
  const [daysInput, setDaysInput] = useState(rule?.kind === 'interval' ? String(rule.every_days) : '1');
  const [selectedDays, setSelectedDays] = useState<number[]>(rule?.kind === 'weekdays' ? rule.weekdays : []);
  const days = Number(daysInput);
  const dateIsValid = /^\d{4}-\d{2}-\d{2}$/.test(start) && start >= '0001-01-01' && start <= '9999-12-31';
  const intervalIsValid = Number.isInteger(days) && days >= 1 && days <= maxRepeatDays;
  const valid = kind === 'off' || (dateIsValid && (kind === 'interval' ? intervalIsValid : selectedDays.length > 0));

  function changeKind(next: Recurrence['kind'] | 'off') {
    if (next === 'weekdays' && !selectedDays.length) {
      setSelectedDays([new Date(`${dateIsValid ? start : today}T00:00:00Z`).getUTCDay() || 7]);
    }
    setKind(next);
  }

  function apply() {
    if (disabled || !valid) return;
    const schedule = { start_on: start, timezone: rule?.timezone ?? timezone };
    if (kind === 'interval') onChange({ ...schedule, kind, every_days: days });
    else if (kind === 'weekdays') onChange({ ...schedule, kind, weekdays: selectedDays });
    else onChange(null);
    close();
  }

  return <div className={popup.settings}>
    <label htmlFor="card-repeat-kind">Режим</label>
    <select id="card-repeat-kind" disabled={disabled} value={kind} onChange={event => changeKind(event.target.value as Recurrence['kind'] | 'off')}>
      <option value="off">Без повтора</option>
      <option value="interval">Через заданное число дней</option>
      <option value="weekdays">По дням недели</option>
    </select>
    {kind === 'interval' && <>
      <label htmlFor="card-repeat-days">Интервал в днях</label>
      <input id="card-repeat-days" type="number" disabled={disabled} min={1} max={maxRepeatDays} step={1} value={daysInput} onChange={event => setDaysInput(event.target.value)} />
    </>}
    {kind === 'weekdays' && <fieldset className={styles.repeatWeekdays} disabled={disabled}>
      <legend>Дни недели</legend>
      {weekdays.map((label, index) => {
        const day = index + 1;
        const checked = selectedDays.includes(day);
        return <label key={day} title={label}>
          <input type="checkbox" aria-label={label} checked={checked} disabled={checked && selectedDays.length === 1} onChange={() => {
            setSelectedDays(checked ? selectedDays.filter(value => value !== day) : [...selectedDays, day].sort((a, b) => a - b));
          }} />{label.slice(0, 2)}
        </label>;
      })}
    </fieldset>}
    {kind !== 'off' && <>
      <label htmlFor="card-repeat-start">Начало повторения</label>
      <input id="card-repeat-start" type="date" disabled={disabled} min="0001-01-01" max="9999-12-31" value={start} onChange={event => setStart(event.target.value)} />
      <p className={styles.agentHint}>{rule?.timezone ?? timezone}</p>
    </>}
    <div className={popup.actions}>
      <button type="button" className={styles.secondary} onClick={close}>Отмена</button>
      <button type="button" className={styles.primary} onClick={apply} disabled={disabled || !valid}>Применить</button>
    </div>
  </div>;
}

export function NextRecurrenceDate({ day }: { day?: string }) {
  return <div className={styles.taskDeadline}>
    <div>Следующее повторение</div>
    {day ? <time dateTime={day}>{formatDate(day)}</time> : <p className={styles.agentHint}>Дата появится после сохранения расписания</p>}
  </div>;
}
