import { useLayoutEffect, useRef } from 'react';
import styles from './AfishaBanner.module.css';

const illustrations = Object.entries(import.meta.glob<string>('./assets/afisha-*.webp', {
  eager: true, import: 'default', query: '?url',
}));
const lastIllustrationKey = 'pts.afisha.last-illustration';
let deck: typeof illustrations = [];
let lastIllustration: string | null = null;

function nextIllustration() {
  if (!deck.length) {
    deck = [...illustrations];
    for (let index = deck.length - 1; index > 0; index--) {
      const other = Math.floor(Math.random() * (index + 1));
      [deck[index], deck[other]] = [deck[other], deck[index]];
    }
    let previous = lastIllustration;
    try { previous ??= window.localStorage.getItem(lastIllustrationKey); } catch { /* Continue without storage. */ }
    if (deck.length > 1 && deck.at(-1)?.[0] === previous) {
      const end = deck.length - 1;
      [deck[0], deck[end]] = [deck[end], deck[0]];
    }
  }
  const illustration = deck.pop();
  if (illustration) {
    lastIllustration = illustration[0];
    try { window.localStorage.setItem(lastIllustrationKey, lastIllustration); } catch { /* Continue without storage. */ }
  }
  return illustration?.[1];
}

export function AfishaBanner({ inSettings = false }: { inSettings?: boolean }) {
  const element = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const root = document.documentElement;
    const banner = element.current;
    if (!banner) return;
    function update() {
      if (!banner || root.dataset.designTheme !== 'console' || banner.style.backgroundImage) return;
      const url = nextIllustration();
      if (url) banner.style.backgroundImage = `url("${url}")`;
    }
    update();
    const observer = new MutationObserver(update);
    observer.observe(root, { attributes: true, attributeFilter: ['data-design-theme'] });
    return () => observer.disconnect();
  }, []);

  return <div ref={element} className={inSettings ? `${styles.banner} ${styles.settings}` : styles.banner} data-afisha-banner="" aria-hidden="true" />;
}
