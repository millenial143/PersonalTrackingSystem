import { invoke, isTauri } from '@tauri-apps/api/core';

const colorNames = ['background', 'surface', 'text', 'muted', 'line', 'accent', 'accent-text', 'soft', 'focus', 'danger', 'danger-bg', 'success', 'overlay', 'shadow'] as const;
export interface Appearance {
  theme: string;
  color_scheme: 'system' | 'light' | 'dark';
  colors: Partial<Record<typeof colorNames[number], string>>;
  font_family: string | null;
  monospace_font_family: string | null;
  warning: string | null;
}

/** Use CSSOM values only, never insert a stylesheet or markup from a file. */
export function applyAppearance(appearance: Appearance, element = document.documentElement): void {
  for (const name of colorNames) element.style.removeProperty(`--${name}`);
  element.style.removeProperty('--font-family');
  element.style.removeProperty('--monospace-font-family');
  element.dataset.colorScheme = appearance.color_scheme;
  for (const name of colorNames) {
    const color = appearance.colors[name];
    if (color && /^#[\da-f]{6}([\da-f]{2})?$/i.test(color)) element.style.setProperty(`--${name}`, color);
  }
  // A quoted CSS family name is a local font lookup. No @font-face, paths or URLs.
  const quoteFamily = (name: string) => `"${name.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"`;
  if (appearance.font_family) element.style.setProperty('--font-family', `${quoteFamily(appearance.font_family)}, system-ui, sans-serif`);
  if (appearance.monospace_font_family) element.style.setProperty('--monospace-font-family', `${quoteFamily(appearance.monospace_font_family)}, monospace`);
}

let reloading: Promise<void> | undefined;
export function reloadAppearance(): Promise<void> {
  if (!isTauri()) return Promise.resolve();
  if (reloading) return reloading;
  reloading = invoke<Appearance>('desktop_appearance').then(appearance => {
    applyAppearance(appearance);
    document.getElementById('appearance-warning')?.remove();
    if (appearance.warning) {
      console.warn(appearance.warning);
      const notice = document.createElement('p');
      notice.id = 'appearance-warning';
      notice.className = 'appearanceWarning';
      notice.setAttribute('role', 'status');
      notice.textContent = appearance.warning;
      document.body.append(notice);
    }
  }).catch(error => { console.warn('Не удалось прочитать оформление', error); }).finally(() => { reloading = undefined; });
  return reloading;
}

const designThemeKey = 'pts.design-theme';
export const designThemes = {
  classic: 'Классическая',
  redesign: 'Орбита',
  console: 'Афиша',
} as const;
export type DesignTheme = keyof typeof designThemes;

export function isDesignTheme(value: string | null): value is DesignTheme {
  return value !== null && Object.hasOwn(designThemes, value);
}

export function readDesignTheme(): DesignTheme {
  try {
    const stored = window.localStorage.getItem(designThemeKey);
    return isDesignTheme(stored) ? stored : 'classic';
  } catch { return 'classic'; }
}

export function saveDesignTheme(theme: DesignTheme): void {
  window.localStorage.setItem(designThemeKey, theme);
  document.documentElement.dataset.designTheme = theme;
}

export function initializeAppearance(): void {
  document.documentElement.dataset.designTheme = readDesignTheme();
  window.addEventListener('storage', event => {
    if (event.key === designThemeKey || event.key === null) document.documentElement.dataset.designTheme = readDesignTheme();
  });
  void reloadAppearance();
  // Returning from an external editor applies the updated file without restarting.
  window.addEventListener('focus', () => { void reloadAppearance(); });
}
