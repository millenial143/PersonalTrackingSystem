import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { TooltipSettings } from '../../../apps/desktop/src/TooltipSettings';

describe('tooltip delay setting', () => {
  const saved = new Map<string, string>();
  beforeEach(() => { saved.clear(); vi.stubGlobal('localStorage', { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => saved.set(key, value), clear: () => saved.clear() }); });
  afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  it('uses the safe default for an invalid stored value and persists a valid choice', () => {
    localStorage.setItem('pts.tooltipDelayMs', '9000');
    render(<TooltipSettings />);
    const input = screen.getByRole('spinbutton', { name: 'Задержка перед показом подсказки, мс' });
    expect(input).toHaveValue(500);
    fireEvent.change(input, { target: { value: '0' } });
    expect(localStorage.getItem('pts.tooltipDelayMs')).toBe('0');
    fireEvent.change(input, { target: { value: '5001' } });
    expect(screen.getByRole('alert')).toHaveTextContent('от 0 до 5000');
    expect(localStorage.getItem('pts.tooltipDelayMs')).toBe('0');
  });

  it('reports storage failure without crashing the settings dialog', () => {
    vi.spyOn(localStorage, 'setItem').mockImplementation(() => { throw new DOMException('Denied', 'SecurityError'); });
    render(<TooltipSettings />);
    fireEvent.change(screen.getByRole('spinbutton'), { target: { value: '750' } });
    expect(screen.getByRole('alert')).toHaveTextContent('Не удалось сохранить настройку');
  });
});
