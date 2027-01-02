import { afterEach, describe, expect, it, vi } from 'vitest';
import { isInactive } from '../../../apps/desktop/src/taskActivity';
import { requiresUser } from '../../../apps/desktop/src/userTask';
import { readTaskPageSize } from '../../../apps/desktop/src/TaskDisplaySettings';

afterEach(() => vi.unstubAllGlobals());
describe('PTS compatibility', () => {
  it('reads legacy task flags and gives present PTS values precedence', () => {
    for (const [key, read] of [['inactive', isInactive], ['requires_user', requiresUser]] as const) {
      expect(read({ extensions: { [`ltt.${key}`]: true } })).toBe(true);
      expect(read({ extensions: { [`ltt.${key}`]: true, [`pts.${key}`]: false } })).toBe(false);
      expect(read({ extensions: { [`ltt.${key}`]: false, [`pts.${key}`]: true } })).toBe(true);
    }
  });
  it('keeps existing page settings until a PTS value is saved', () => {
    const stored = new Map([['ltt.task-page-size', '9'], ['ltt.task-page-sizes', '{"inactive":13}']]);
    vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null });
    expect(readTaskPageSize('active')).toBe(9);
    expect(readTaskPageSize('inactive')).toBe(13);
    stored.set('pts.task-page-sizes', '{"inactive":4}');
    expect(readTaskPageSize('inactive')).toBe(4);
  });
});
