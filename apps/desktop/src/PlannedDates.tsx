import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { CalendarDays, ChevronLeft, ChevronRight, X } from 'lucide-react';
import { formatDate, localDay, plannedDatesLabel } from './plannedDates';
import styles from './PlannedDates.module.css';

export function PlannedDates({ value, onChange, disabled }: { value: string[]; onChange: (days: string[]) => void; disabled: boolean }) {
  const [open, setOpen] = useState(false);
  const [month, setMonth] = useState(() => {
    const date = new Date(`${value[0] ?? localDay()}T12:00:00`);
    return new Date(date.getFullYear(), date.getMonth(), 1, 12);
  });
  const anchor = useRef<HTMLDivElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  function openCalendar(element: HTMLElement) {
    opener.current = element;
    setOpen(true);
  }
  useLayoutEffect(() => {
    if (!open || !popup.current || !anchor.current) return;
    const panel = popup.current, control = anchor.current;
    function place() {
      const box = control.getBoundingClientRect();
      const width = panel.offsetWidth, height = panel.offsetHeight;
      const below = box.bottom + 5;
      panel.style.top = `${Math.max(8, Math.min(window.innerHeight - height - 8, below + height <= window.innerHeight - 8 ? below : box.top - height - 5))}px`;
      panel.style.left = `${Math.max(8, Math.min(box.left, window.innerWidth - width - 8))}px`;
    }
    function outside(event: Event) {
      if (event.target instanceof Node && !panel.contains(event.target) && !control.contains(event.target)) setOpen(false);
    }
    function escape(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        opener.current?.focus();
      }
    }
    place();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(place);
    observer?.observe(panel);
    if (opener.current?.tagName === 'BUTTON') {
      const day = panel.querySelector<HTMLElement>('[aria-pressed="true"]') ?? panel.querySelector<HTMLElement>('[aria-pressed]');
      day?.focus({ preventScroll: true });
    }
    window.addEventListener('resize', place);
    document.addEventListener('scroll', place, true);
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside);
    document.addEventListener('keydown', escape, true);
    return () => {
      observer?.disconnect();
      window.removeEventListener('resize', place);
      document.removeEventListener('scroll', place, true);
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside);
      document.removeEventListener('keydown', escape, true);
    };
  }, [open]);
  const painting = useRef<{ remove: boolean; previous: string } | null>(null);
  const latest = useRef(value); latest.current = value;
  useEffect(() => {
    const stop = () => { painting.current = null; };
    window.addEventListener('mouseup', stop); window.addEventListener('blur', stop);
    return () => { window.removeEventListener('mouseup', stop); window.removeEventListener('blur', stop); };
  }, []);
  function update(day: string, remove: boolean, previous = day) {
    if (disabled) return;
    const days = new Set(latest.current);
    const start = new Date(`${previous < day ? previous : day}T12:00:00`);
    const end = previous < day ? day : previous;
    for (let cursor = start; localDay(cursor) <= end; cursor.setDate(cursor.getDate() + 1)) {
      if (remove) days.delete(localDay(cursor)); else days.add(localDay(cursor));
    }
    const next = [...days].sort(); latest.current = next; onChange(next);
  }
  const count = new Date(month.getFullYear(), month.getMonth() + 1, 0).getDate();
  const offset = (month.getDay() + 6) % 7;
  return <div className={styles.planning}>
    <div ref={anchor} className={styles.actions}>
      <input id="card-planned" aria-haspopup="dialog" aria-expanded={open} onClick={event => { event.preventDefault(); openCalendar(event.currentTarget); }} type="date" value={value[0] ?? ''} disabled={disabled} onChange={event => onChange(event.target.value ? [event.target.value] : [])} />
      <button type="button" aria-label="Выбрать плановые даты" aria-expanded={open} disabled={disabled} title={value.map(formatDate).join(', ')} onClick={event => open ? setOpen(false) : openCalendar(event.currentTarget)}><CalendarDays size={15} aria-hidden="true" /> {value.length > 1 ? plannedDatesLabel(value) : ''}</button>
      <button type="button" aria-label="Убрать плановую дату" disabled={disabled} onClick={() => onChange([])}><X size={15} aria-hidden="true" /></button>
    </div>
    {open && createPortal(<div ref={popup} role="dialog" className={styles.calendar} aria-label="Календарь плановых дат">
      <div className={styles.header}>
        <button type="button" aria-label="Предыдущий месяц" onClick={() => setMonth(new Date(month.getFullYear(), month.getMonth() - 1, 1, 12))}><ChevronLeft size={16} /></button>
        <span>{month.toLocaleDateString('ru-RU', { month: 'long', year: 'numeric' })}</span>
        <button type="button" aria-label="Следующий месяц" onClick={() => setMonth(new Date(month.getFullYear(), month.getMonth() + 1, 1, 12))}><ChevronRight size={16} /></button>
      </div>
      <div className={styles.grid}>
        {['Пн', 'Вт', 'Ср', 'Чт', 'Пт', 'Сб', 'Вс'].map(day => <span className={styles.weekday} key={day}>{day}</span>)}
        {Array.from({ length: offset }, (_, i) => <span key={`empty-${i}`} />)}
        {Array.from({ length: count }, (_, i) => {
          const day = localDay(new Date(month.getFullYear(), month.getMonth(), i + 1, 12));
          return <button key={day} type="button" aria-label={formatDate(day)} aria-pressed={value.includes(day)} className={value.includes(day) ? styles.selected : ''} disabled={disabled}
            onMouseDown={event => { if (event.button !== 0 && event.button !== 2) return; event.preventDefault(); painting.current = { remove: event.button === 2, previous: day }; update(day, event.button === 2); }}
            onMouseEnter={() => { const gesture = painting.current; if (gesture) { update(day, gesture.remove, gesture.previous); gesture.previous = day; } }}
            onContextMenu={event => { event.preventDefault(); update(day, true); }}
            onClick={event => { if (event.detail === 0) update(day, latest.current.includes(day)); }}>{i + 1}</button>;
        })}
      </div>
      <p className={styles.hint}>ЛКМ — добавить дни, ПКМ — убрать. Можно протянуть мышью. С клавиатуры — Tab и пробел.</p>
    </div>, document.body)}
  </div>;
}
