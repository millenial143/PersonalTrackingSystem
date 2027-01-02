import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { ProjectView } from '../../../apps/desktop/src/bridge';
import { ProjectTree } from '../../../apps/desktop/src/ProjectTree';

function makeSpace(id: string, name: string, path = ''): ProjectView {
  return { project_id: id, name, canonical_path: path, availability: 'available', etag: id, diagnostics: [], project: null };
}

const projects = [
  makeSpace('personal', 'Личное'),
  makeSpace('work', 'Работа', '/work'),
  makeSpace('child', 'Дочернее', '/work/child'),
];

function mount() {
  return render(<ProjectTree projects={projects} personalId="personal" selectedId="personal" disabled={false} onSelect={vi.fn()} />);
}

beforeEach(() => {
  const values = new Map<string, string>();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it('restores a custom icon for the existing personal space', () => {
  const view = mount();
  fireEvent.contextMenu(screen.getByRole('button', { name: 'Личное' }));
  fireEvent.click(screen.getByRole('menuitem', { name: 'Выбрать иконку' }));
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Звезда' }));
  view.unmount();
  mount();
  const personal = screen.getByRole('button', { name: 'Личное' });
  expect(personal).toHaveAttribute('aria-current', 'page');
  fireEvent.contextMenu(personal);
  fireEvent.click(screen.getByRole('menuitem', { name: 'Выбрать иконку' }));
  expect(screen.getByRole('menuitemradio', { name: 'Звезда' })).toHaveAttribute('aria-checked', 'true');
});

it('opens an icon-only chooser on the selected icon and supports spatial keyboard navigation', () => {
  mount();
  const personal = screen.getByRole('button', { name: 'Личное' });
  fireEvent.contextMenu(personal);
  fireEvent.click(screen.getByRole('menuitem', { name: 'Выбрать иконку' }));
  const home = screen.getByRole('menuitemradio', { name: 'Дом' });
  expect(home).toHaveFocus();
  expect(home.textContent).toBe('');
  fireEvent.keyDown(home, { key: 'ArrowDown' });
  const heart = screen.getByRole('menuitemradio', { name: 'Сердце' });
  expect(heart).toHaveFocus();
  fireEvent.keyDown(heart, { key: 'ArrowRight' });
  const star = screen.getByRole('menuitemradio', { name: 'Звезда' });
  expect(star).toHaveFocus();
  fireEvent.click(star);
  expect(personal).toHaveFocus();
});

it('restores sibling drag order while keeping nested spaces under their existing parent', () => {
  const view = mount();
  const personal = screen.getByRole('button', { name: 'Личное' });
  const work = screen.getByRole('button', { name: 'Работа' });
  const dataTransfer = { setData: vi.fn() };
  fireEvent.dragStart(work, { dataTransfer });
  fireEvent.drop(personal, { dataTransfer });
  fireEvent.dragEnd(work);
  view.unmount();
  mount();
  const root = screen.getByRole('list');
  expect(within(root).getAllByRole('listitem').map(item => item.textContent)).toEqual(['Работа', 'Личное']);
  fireEvent.click(screen.getByRole('button', { name: 'Развернуть пространство: Работа' }));
  expect(within(within(root).getAllByRole('listitem')[0]).getByRole('button', { name: 'Дочернее' })).toBeInTheDocument();
});

it('expands a project independently with the trailing button', () => {
  const onSelect = vi.fn();
  render(<ProjectTree projects={projects} personalId="personal" selectedId="personal" disabled={false} onSelect={onSelect} />);
  const project = screen.getByRole('button', { name: 'Работа' });
  const toggle = screen.getByRole('button', { name: 'Развернуть пространство: Работа' });
  expect(project.nextElementSibling).toBe(toggle);
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute('aria-expanded', 'true');
  expect(onSelect).not.toHaveBeenCalled();
  fireEvent.click(project);
  expect(onSelect).toHaveBeenCalledWith('work');
});
