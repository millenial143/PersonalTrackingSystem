import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { ChevronDown } from 'lucide-react';
import styles from './CardPopover.module.css';

export function CardPopover({ id, label, value, disabled, descriptionId, children }: {
  id: string;
  label: string;
  value: string;
  disabled?: boolean;
  descriptionId?: string;
  children: (close: () => void) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const visible = open && !disabled;
  const panelId = `${id}-popover`;
  function close() {
    setOpen(false);
    trigger.current?.focus({ preventScroll: true });
  }

  useLayoutEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);

  useLayoutEffect(() => {
    const anchor = trigger.current;
    const popup = panel.current;
    if (!visible || !anchor || !popup) return;

    function place() {
      if (!anchor || !popup) return;
      const edge = 8;
      const gap = 5;
      const box = anchor.getBoundingClientRect();
      const width = popup.offsetWidth;
      const height = popup.offsetHeight;
      const below = box.bottom + gap;
      const top = below + height <= window.innerHeight - edge ? below : box.top - height - gap;
      popup.style.left = `${Math.max(edge, Math.min(box.left, document.documentElement.clientWidth - width - edge))}px`;
      popup.style.top = `${Math.max(edge, Math.min(top, window.innerHeight - height - edge))}px`;
    }
    function dismissOutside(event: Event) {
      if (event.target instanceof Node && !anchor?.contains(event.target) && !popup?.contains(event.target)) setOpen(false);
    }

    place();
    const first = popup.querySelector<HTMLElement>('[data-popover-autofocus]') ??
      popup.querySelector<HTMLElement>('input:not(:disabled), select:not(:disabled), button:not(:disabled)') ??
      popup;
    first.focus({ preventScroll: true });
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(place);
    observer?.observe(popup);
    observer?.observe(anchor);
    window.addEventListener('resize', place);
    document.addEventListener('scroll', place, true);
    document.addEventListener('pointerdown', dismissOutside, true);
    document.addEventListener('focusin', dismissOutside);
    return () => {
      observer?.disconnect();
      window.removeEventListener('resize', place);
      document.removeEventListener('scroll', place, true);
      document.removeEventListener('pointerdown', dismissOutside, true);
      document.removeEventListener('focusin', dismissOutside);
    };
  }, [visible]);

  return <>
    <button ref={trigger} id={id} type="button" className={styles.trigger} tabIndex={-1}
      aria-label={label} aria-describedby={descriptionId ? `${id}-value ${descriptionId}` : `${id}-value`} aria-haspopup="dialog" aria-expanded={visible}
      aria-controls={visible ? panelId : undefined}
      title={value} disabled={disabled} onClick={() => setOpen(current => !current)}>
      <span id={`${id}-value`} className={styles.value}>{value}</span><ChevronDown size={14} aria-hidden="true" />
    </button>
    {visible && createPortal(
      <div ref={panel} id={panelId} className={styles.panel} role="dialog" aria-label={label} tabIndex={-1}
        onKeyDown={event => {
          if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
            event.preventDefault();
            event.stopPropagation();
            return;
          }
          if (event.key !== 'Escape') return;
          event.preventDefault();
          event.stopPropagation();
          close();
        }}>
        {children(close)}
      </div>, document.body,
    )}
  </>;
}
