import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { CardChoice } from '../../../apps/desktop/src/CardChoice';

const options = [
  { value: '', label: 'Без родительской задачи' },
  { value: 'draft', label: 'Подготовить черновик', search: '12' },
  { value: 'review', label: 'Проверить материалы', search: '34' },
];

describe('Task card choices', () => {
  it('skips the closed trigger on Tab and chooses a parent by number', async () => {
    const onChange = vi.fn();
    const user = userEvent.setup();
    render(<><input aria-label="До выбора" />
      <CardChoice id="parent" label="Родительская задача" value="" options={options} search={{ label: "Поиск родительской задачи", placeholder: "Название или номер" }} onChange={onChange} />
      <input aria-label="После выбора" /></>);
    const trigger = screen.getByRole('button', { name: 'Родительская задача' });
    screen.getByRole('textbox', { name: 'До выбора' }).focus();
    await user.tab();
    expect(screen.getByRole('textbox', { name: 'После выбора' })).toHaveFocus();

    await user.click(trigger);
    const dialog = screen.getByRole('dialog');
    const search = within(dialog).getByRole('searchbox');
    expect(search).toHaveFocus();
    await user.type(search, '№34');
    expect(within(dialog).getByRole('option', { name: 'Без родительской задачи', selected: true })).toBeVisible();
    expect(within(dialog).queryByRole('option', { name: 'Подготовить черновик' })).toBeNull();
    await user.keyboard('{Enter}');
    expect(onChange).toHaveBeenCalledExactlyOnceWith('review');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it('moves focus between options and dismisses without applying on Escape', () => {
    const onChange = vi.fn();
    render(<CardChoice id="category" label="Категория" value="draft" options={options} onChange={onChange} />);
    const trigger = screen.getByRole('button');
    fireEvent.click(trigger);
    expect(screen.getByRole('option', { selected: true })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' });
    expect(screen.getByRole('option', { name: 'Проверить материалы' })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
    expect(trigger).toHaveFocus();
  });
});
