import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';
import type { ComponentProps } from 'react';
import { Tooltip } from '../../../apps/desktop/src/Tooltip';

describe('Tooltip', () => {
  const saved = new Map<string, string>();
  beforeEach(() => { saved.clear(); vi.stubGlobal('localStorage', { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => saved.set(key, value), clear: () => saved.clear() }); });
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

  it('waits the default delay on hover, associates the tooltip accessibly, and hides on leave', () => {
    vi.useFakeTimers();
    render(<Tooltip content="Подсказка"><button type="button">Помощь</button></Tooltip>);
    const trigger = screen.getByRole('button', { name: 'Помощь' });
    fireEvent.mouseEnter(trigger.parentElement!);
    expect(screen.queryByRole('tooltip')).toBeNull();
    act(() => vi.advanceTimersByTime(400));
    expect(screen.queryByRole('tooltip')).toBeNull();
    fireEvent.mouseOver(trigger, { relatedTarget: trigger.parentElement });
    act(() => vi.advanceTimersByTime(100));
    const tip = screen.getByRole('tooltip', { name: 'Подсказка' });
    expect(trigger.getAttribute('aria-describedby')).toBe(tip.id);
    fireEvent.mouseLeave(trigger);
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('shows on focus and closes with Escape', () => {
    vi.useFakeTimers();
    render(<Tooltip content="Клавиатура"><button type="button">Триггер</button></Tooltip>);
    const trigger = screen.getByRole('button', { name: 'Триггер' });
    fireEvent.focus(trigger); act(() => vi.advanceTimersByTime(500));
    expect(screen.getByRole('tooltip')).toBeTruthy();
    fireEvent.keyDown(trigger, { key: 'Escape' });
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('cancels a pending display when unmounted', () => {
    vi.useFakeTimers();
    const ui = render(<Tooltip content="Позже"><button type="button">Триггер</button></Tooltip>);
    fireEvent.mouseEnter(screen.getByRole('button').parentElement!);
    ui.unmount(); act(() => vi.advanceTimersByTime(1000));
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('keeps the portal inside the viewport and flips above a trigger near the bottom edge', () => {
    vi.useFakeTimers();
    Object.defineProperty(window, 'innerWidth', { configurable: true, value: 200 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, value: 200 });
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      if (this.getAttribute('role') === 'tooltip') return { x: 0, y: 0, left: 0, top: 0, right: 80, bottom: 30, width: 80, height: 30, toJSON: () => ({}) } as DOMRect;
      return { x: 180, y: 160, left: 180, top: 160, right: 200, bottom: 180, width: 20, height: 20, toJSON: () => ({}) } as DOMRect;
    });
    render(<Tooltip content="У края"><button type="button">Край</button></Tooltip>);
    fireEvent.mouseEnter(screen.getByRole('button', { name: 'Край' }).parentElement!);
    act(() => vi.advanceTimersByTime(500));
    const tip = screen.getByRole('tooltip');
    expect(tip.style.left).toBe('152px');
    expect(tip.style.top).toBe('122px');
  });

  it('does not add a second tab stop around nested or custom interactive children', () => {
    vi.useFakeTimers();
    function CustomButton(props: ComponentProps<'button'>) { return <button {...props} />; }
    const ui = render(<><Tooltip content="Поле"><label htmlFor="inside">Вложенное поле<input id="inside" aria-label="Поле" /></label></Tooltip><Tooltip content="Кнопка"><CustomButton>Компонент</CustomButton></Tooltip></>);
    const anchors = ui.container.querySelectorAll('span[class*="anchor"]');
    expect(anchors[0]).not.toHaveAttribute('tabindex');
    expect(anchors[1]).not.toHaveAttribute('tabindex');
    const field = screen.getByRole('textbox', { name: 'Поле' });
    fireEvent.focus(field); act(() => vi.advanceTimersByTime(500));
    expect(field.getAttribute('aria-describedby')).toBe(screen.getByRole('tooltip', { name: 'Поле' }).id);
    expect(screen.getByRole('button', { name: 'Компонент' })).toBeTruthy();
  });
});
