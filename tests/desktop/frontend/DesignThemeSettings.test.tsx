import { fireEvent, render, screen } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import { initializeAppearance } from '../../../apps/desktop/src/appearance';
import { DesignThemeSettings } from '../../../apps/desktop/src/DesignThemeSettings';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: () => false }));

it('selects Афиша, restores it at startup and follows changes from another window', () => {
  const key = 'pts.design-theme';
  const storage = new Map<string, string>([[key, 'retired-theme']]);
  const listen = vi.spyOn(window, 'addEventListener');
  vi.stubGlobal('localStorage', {
    getItem: (name: string) => storage.get(name) ?? null,
    setItem: (name: string, value: string) => storage.set(name, value),
  });

  const settings = render(<DesignThemeSettings disabled={false} />);
  try {
    const select = screen.getByLabelText('Тема');
    expect(select).toHaveValue('classic');
    expect(screen.getByRole('option', { name: 'Афиша' })).toHaveValue('console');
    fireEvent.change(select, { target: { value: 'console' } });
    expect(storage.get(key)).toBe('console');
    expect(document.documentElement.dataset.designTheme).toBe('console');

    delete document.documentElement.dataset.designTheme;
    initializeAppearance();
    expect(document.documentElement.dataset.designTheme).toBe('console');

    storage.set(key, 'redesign');
    fireEvent(window, new StorageEvent('storage', { key, newValue: 'redesign' }));
    expect(document.documentElement.dataset.designTheme).toBe('redesign');
    expect(select).toHaveValue('redesign');
  } finally {
    settings.unmount();
    for (const [type, handler] of listen.mock.calls) {
      if (type === 'focus' || type === 'storage') window.removeEventListener(type, handler);
    }
    listen.mockRestore();
    vi.unstubAllGlobals();
    delete document.documentElement.dataset.designTheme;
  }
});
