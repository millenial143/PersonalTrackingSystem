const storageKey = 'pts.desktop.space-layout.v1';

export type SpaceLayout = { order: string[]; icons: Record<string, string> };

export function readSpaceLayout(): SpaceLayout {
  try {
    const stored = JSON.parse(window.localStorage.getItem(storageKey) ?? 'null');
    return {
      order: Array.isArray(stored?.order) ? stored.order.filter((id: unknown) => typeof id === 'string') : [],
      icons: stored?.icons && typeof stored.icons === 'object' && !Array.isArray(stored.icons) ? stored.icons : {},
    };
  } catch {
    return { order: [], icons: {} };
  }
}

export function saveSpaceLayout(layout: SpaceLayout) {
  try { window.localStorage.setItem(storageKey, JSON.stringify(layout)); } catch { /* The active layout still works in memory. */ }
}

export function placeSpace(order: string[], siblings: string[], source: string, target: string, after: boolean): string[] {
  const reordered = siblings.filter(id => id !== source);
  reordered.splice(reordered.indexOf(target) + Number(after), 0, source);
  const siblingSet = new Set(siblings);
  return [...order.filter(id => !siblingSet.has(id)), ...reordered];
}
