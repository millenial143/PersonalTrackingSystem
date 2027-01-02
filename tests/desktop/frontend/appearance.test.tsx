import { afterEach, describe, expect, it, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { DesignThemeSettings } from '../../../apps/desktop/src/DesignThemeSettings';
import { applyAppearance, initializeAppearance, reloadAppearance } from '../../../apps/desktop/src/appearance';
import type { Appearance } from '../../../apps/desktop/src/appearance';
import { invoke, isTauri } from '@tauri-apps/api/core';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));

const defaults: Appearance = { theme: 'system', color_scheme: 'system', colors: {}, font_family: null, monospace_font_family: null, warning: null };

afterEach(() => {
  document.documentElement.removeAttribute('style');
  delete document.documentElement.dataset.colorScheme;
  document.getElementById('appearance-warning')?.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('file appearance', () => {
  it('applies a partial palette and local fonts, then clears overrides when returning to system', () => {
    applyAppearance({ ...defaults, theme: 'violet', color_scheme: 'dark', colors: { accent: '#CEACFF', overlay: '#00000066' }, font_family: 'Noto Sans', monospace_font_family: 'JetBrains Mono' });
    expect(document.documentElement.dataset.colorScheme).toBe('dark');
    expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#CEACFF');
    expect(document.documentElement.style.getPropertyValue('--font-family')).toBe('"Noto Sans", system-ui, sans-serif');
    expect(document.documentElement.style.getPropertyValue('--monospace-font-family')).toBe('"JetBrains Mono", monospace');
    applyAppearance(defaults);
    expect(document.documentElement.dataset.colorScheme).toBe('system');
    expect(document.documentElement.style.getPropertyValue('--accent')).toBe('');
    expect(document.documentElement.style.getPropertyValue('--font-family')).toBe('');
    expect(document.documentElement.style.getPropertyValue('--monospace-font-family')).toBe('');
  });

  it('rejects non-hex colors and quotes punctuation as a single local font name', () => {
    const font = 'A"; color: red; \\url(file:///etc/passwd)';
    applyAppearance({ ...defaults, colors: { accent: 'url(file:///etc/passwd)' }, font_family: font });
    expect(document.documentElement.style.getPropertyValue('--accent')).toBe('');
    expect(document.documentElement.style.getPropertyValue('color')).toBe('');
    expect(document.documentElement.style.getPropertyValue('--font-family')).toBe('"A\\"; color: red; \\\\url(file:///etc/passwd)", system-ui, sans-serif');
    expect(document.querySelector('style, link[rel="stylesheet"]')).toBeNull();
  });

  it('shows malformed config diagnostics as text and removes them after a successful reload', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    vi.mocked(invoke).mockResolvedValueOnce({ ...defaults, warning: '<img src=x onerror=alert(1)> invalid file' });
    await reloadAppearance();
    expect(document.getElementById('appearance-warning')?.textContent).toContain('<img');
    expect(document.querySelector('#appearance-warning img')).toBeNull();
    expect(document.getElementById('appearance-warning')?.getAttribute('role')).toBe('status');
    vi.mocked(invoke).mockResolvedValueOnce(defaults);
    await reloadAppearance();
    expect(document.getElementById('appearance-warning')).toBeNull();
  });

  it('reloads from the fixed backend command on focus and never accesses desktop files in browser preview', async () => {
    const listener = vi.spyOn(window, 'addEventListener');
    vi.mocked(invoke).mockResolvedValue(defaults);
    initializeAppearance();
    await reloadAppearance();
    const onFocus = listener.mock.calls.find(([type]) => type === 'focus')?.[1] as EventListener;
    expect(onFocus).toBeTypeOf('function');
    onFocus(new Event('focus'));
    await reloadAppearance();
    expect(invoke).toHaveBeenLastCalledWith('desktop_appearance');
    window.removeEventListener('focus', onFocus);
    vi.mocked(invoke).mockClear();
    vi.mocked(isTauri).mockReturnValueOnce(false);
    await reloadAppearance();
    expect(invoke).not.toHaveBeenCalled();
  });
});

it('switches the design, restores it at startup and keeps file palette overrides', () => {
  const saved = new Map<string, string>();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => saved.set(key, value),
  });
  render(<DesignThemeSettings disabled={false} />);
  const select = screen.getByLabelText('Тема');
  expect(select).toHaveValue('classic');
  fireEvent.change(select, { target: { value: 'redesign' } });
  expect(document.documentElement.dataset.designTheme).toBe('redesign');
  delete document.documentElement.dataset.designTheme;
  vi.mocked(isTauri).mockReturnValueOnce(false);
  initializeAppearance();
  applyAppearance({ ...defaults, colors: { accent: '#CEACFF' } });
  expect(document.documentElement.dataset.designTheme).toBe('redesign');
  expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#CEACFF');
  fireEvent.change(select, { target: { value: 'classic' } });
  expect(document.documentElement.dataset.designTheme).toBe('classic');
});
