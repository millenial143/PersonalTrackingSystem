import { render } from '@testing-library/react';
import { expect, it } from 'vitest';
import { AfishaBanner } from '../../../apps/desktop/src/AfishaBanner';

it('keeps the artwork during a page visit and rotates through all 15 on page changes', () => {
  const root = document.documentElement;
  const previous = root.dataset.designTheme;
  root.dataset.designTheme = 'console';
  const { container, rerender, unmount } = render(<AfishaBanner key="page-0" />);
  const currentArt = () => container.querySelector('div')?.style.backgroundImage;
  try {
    const first = currentArt();
    expect(first).toContain('url(');
    rerender(<AfishaBanner key="page-0" inSettings />);
    expect(currentArt()).toBe(first);
    const cycle = [first];
    for (let visit = 1; visit < 15; visit++) {
      rerender(<AfishaBanner key={`page-${visit}`} />);
      cycle.push(currentArt());
    }
    expect(new Set(cycle).size).toBe(15);
    rerender(<AfishaBanner key="next-cycle" />);
    expect(currentArt()).not.toBe(cycle.at(-1));
  } finally {
    unmount();
    if (previous === undefined) delete root.dataset.designTheme;
    else root.dataset.designTheme = previous;
  }
});
