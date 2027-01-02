import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { DatePicker } from '../../../apps/desktop/src/PlannedDates';
import { formatDate, nearestPlannedDate, plannedDates, plannedDatesLabel } from '../../../apps/desktop/src/plannedDates';

function Picker({ disabled = false }: { disabled?: boolean }) {
  const [dates, setDates] = useState(['2026-12-01']);
  return <><label htmlFor="card-planned">Плановая дата</label><DatePicker value={dates} onChange={setDates} disabled={disabled} /><output>{JSON.stringify(dates)}</output></>;
}
describe('multiple planned dates', () => {
  it('opens from the date field outside the layout and returns focus on Escape', () => {
    const { container } = render(<Picker />);
    const field = screen.getByLabelText('Плановая дата');
    fireEvent.click(field);
    expect(container).not.toContainElement(screen.getByRole('dialog'));
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(field).toHaveFocus();
    fireEvent.click(field);
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('paints continuous ranges, adds independent dates and erases with the right mouse button', () => {
    render(<Picker />);
    fireEvent.click(screen.getByLabelText('Плановая дата'));
    const day = (value: string) => screen.getByRole('button', { name: value });
    fireEvent.mouseDown(day('07.12.2026'), { button: 0 });
    fireEvent.mouseEnter(day('09.12.2026'));
    fireEvent.mouseUp(window);
    fireEvent.mouseDown(day('15.12.2026'), { button: 0 });
    fireEvent.mouseUp(window);
    expect(screen.getByRole('status')).toHaveTextContent('["2026-12-01","2026-12-07","2026-12-08","2026-12-09","2026-12-15"]');
    fireEvent.mouseDown(day('08.12.2026'), { button: 2 });
    fireEvent.mouseEnter(day('09.12.2026'));
    fireEvent.mouseUp(window);
    expect(day('07.12.2026')).toHaveAttribute('aria-pressed', 'true');
    expect(day('08.12.2026')).toHaveAttribute('aria-pressed', 'false');
    expect(day('09.12.2026')).toHaveAttribute('aria-pressed', 'false');
    expect(day('15.12.2026')).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(day('15.12.2026'), { detail: 0 });
    expect(day('15.12.2026')).toHaveAttribute('aria-pressed', 'false');
  });
  it('keeps disabled planning read-only and can clear all selected days', () => {
    const ui = render(<Picker disabled />);
    expect(screen.getByLabelText('Плановая дата')).toBeDisabled();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    ui.unmount(); render(<Picker />);
    fireEvent.click(screen.getByLabelText('Плановая дата'));
    fireEvent.click(screen.getByRole('button', { name: 'Убрать плановую дату' }));
    expect(screen.getByRole('status')).toHaveTextContent('[]');
  });
  it('prefers the nearest future day, uses the last past day and formats summaries', () => {
    const days = ['2026-12-01', '2026-12-07', '2026-12-20'];
    expect(nearestPlannedDate(days, '2026-12-05')).toBe('2026-12-07');
    expect(nearestPlannedDate(days, '2026-12-30')).toBe('2026-12-20');
    expect(plannedDatesLabel(days, '2026-12-05')).toBe('07.12.2026 +2');
    expect(formatDate('2026-01-02')).toBe('02.01.2026');
    expect(plannedDates({ extensions: {}, planned_on: '2026-12-01' })).toEqual(['2026-12-01']);
    expect(plannedDates({ extensions: { 'pts.planned_dates': days }, planned_on: days[0] })).toEqual(days);
  });
});
