import { Children, cloneElement, isValidElement, useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactNode, ReactElement, HTMLAttributes } from 'react';
import { createPortal } from 'react-dom';
import styles from './Tooltip.module.css';

const STORAGE_KEY = 'pts.tooltipDelayMs';
const DEFAULT_DELAY = 500;
const DELAY_EVENT = 'pts-tooltip-delay-change';

export function readTooltipDelay(): number {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw === null) return DEFAULT_DELAY;
    const parsed = Number(raw);
    return Number.isInteger(parsed) && parsed >= 0 && parsed <= 5000 ? parsed : DEFAULT_DELAY;
  } catch { return DEFAULT_DELAY; }
}

export function saveTooltipDelay(value: number): boolean {
  if (!Number.isInteger(value) || value < 0 || value > 5000) return false;
  try { localStorage.setItem(STORAGE_KEY, String(value)); window.dispatchEvent(new Event(DELAY_EVENT)); return true; }
  catch { return false; }
}

export function Tooltip({ content, children, className }: { content: string; children: ReactNode; className?: string }) {
  const id = useId();
  const root = useRef<HTMLSpanElement>(null);
  const tipRef = useRef<HTMLSpanElement>(null);
  const timer = useRef<number | null>(null);
  const [visible, setVisible] = useState(false);
  const [delay, setDelay] = useState(readTooltipDelay);
  const [position, setPosition] = useState({ left: 0, top: 0 });
  const clearTimer = useCallback(() => { if (timer.current !== null) window.clearTimeout(timer.current); timer.current = null; }, []);
  const hide = useCallback(() => { clearTimer(); setVisible(false); }, [clearTimer]);
  const show = useCallback(() => {
    clearTimer();
    const reveal = () => {
      const rect = root.current?.getBoundingClientRect();
      if (!rect) return;
      setPosition({ left: rect.left + rect.width / 2, top: rect.bottom + 8 });
      setVisible(true);
    };
    if (delay === 0) reveal(); else timer.current = window.setTimeout(reveal, delay);
  }, [clearTimer, delay]);
  useEffect(() => {
    const update = () => setDelay(readTooltipDelay());
    window.addEventListener(DELAY_EVENT, update);
    window.addEventListener('storage', update);
    return () => { window.removeEventListener(DELAY_EVENT, update); window.removeEventListener('storage', update); clearTimer(); };
  }, [clearTimer]);
  useEffect(() => {
    if (!visible) return;
    const updatePosition = () => {
      const rect = root.current?.getBoundingClientRect();
      if (rect) setPosition({ left: rect.left + rect.width / 2, top: rect.bottom + 8 });
    };
    window.addEventListener('resize', updatePosition); window.addEventListener('scroll', updatePosition, true);
    return () => { window.removeEventListener('resize', updatePosition); window.removeEventListener('scroll', updatePosition, true); };
  }, [visible]);
  useLayoutEffect(() => {
    if (!visible || !tipRef.current || !root.current) return;
    const tip = tipRef.current.getBoundingClientRect();
    const anchor = root.current.getBoundingClientRect();
    const left = Math.max(tip.width / 2 + 8, Math.min(position.left, window.innerWidth - tip.width / 2 - 8));
    const top = position.top + tip.height > window.innerHeight - 8 ? Math.max(8, anchor.top - tip.height - 8) : position.top;
    if (left !== position.left || top !== position.top) setPosition({ left, top });
  }, [visible, position]);
  useLayoutEffect(() => {
    if (!visible || !root.current) return;
    const target = root.current.querySelector<HTMLElement>('button,a,input,select,textarea,[tabindex]')
      ?? root.current.querySelector<HTMLElement>(':scope > span[tabindex]');
    if (!target) return;
    const previous = target.getAttribute('aria-describedby');
    const ids = new Set((previous ?? '').split(/\s+/).filter(Boolean));
    ids.add(id);
    target.setAttribute('aria-describedby', Array.from(ids).join(' '));
    return () => { if (previous === null) target.removeAttribute('aria-describedby'); else target.setAttribute('aria-describedby', previous); };
  }, [visible, id]);

  function escape(event: KeyboardEvent) { if (event.key === 'Escape') hide(); }
  const child = isValidElement(children) ? children as ReactElement<HTMLAttributes<HTMLElement>> : null;
  const focusableChild = child && (typeof child.type !== 'string' || 'tabIndex' in child.props || ['button', 'a', 'input', 'select', 'textarea'].includes(String(child.type)))
    ? cloneElement(child, { ...(visible ? { 'aria-describedby': [child.props['aria-describedby'], id].filter(Boolean).join(' ') } : {}), onKeyDown: event => { child.props.onKeyDown?.(event); escape(event); } } as Partial<HTMLAttributes<HTMLElement>>)
    : <span tabIndex={child && containsFocusable(child.props.children) ? undefined : 0} onKeyDown={escape} aria-describedby={visible ? id : undefined}>{children}</span>;

  return <span ref={root} className={`${styles.anchor} ${className ?? ''}`} onMouseEnter={show} onMouseLeave={hide} onFocusCapture={show} onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) hide(); }} onKeyDown={escape}>
    {focusableChild}
    {visible && createPortal(<span ref={tipRef} id={id} role="tooltip" className={styles.tooltip} style={{ left: position.left, top: position.top }}>{content}</span>, document.body)}
  </span>;
}

function containsFocusable(children: ReactNode): boolean {
  return Children.toArray(children).some(child => {
    if (!isValidElement(child)) return false;
    const element = child as ReactElement<{ children?: ReactNode; tabIndex?: number }>;
    if (typeof element.type !== 'string') return true;
    if (['button', 'a', 'input', 'select', 'textarea'].includes(element.type) || element.props.tabIndex !== undefined) return true;
    return containsFocusable(element.props.children);
  });
}
