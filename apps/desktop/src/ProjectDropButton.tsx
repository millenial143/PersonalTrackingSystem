import { useEffect, useRef, useState } from 'react';
import { FolderPlus } from 'lucide-react';
import { listenProjectDrop } from './bridge';
import styles from './App.module.css';

export function ProjectDropButton({ disabled, onClick, onDrop, onError }: {
  disabled: boolean; onClick: () => void; onDrop: (path: string) => void; onError: (error: unknown) => void;
}) {
  const button = useRef<HTMLButtonElement>(null);
  const latest = useRef({ disabled, onDrop, onError });
  latest.current = { disabled, onDrop, onError };
  const [hovering, setHovering] = useState(false);
  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    void listenProjectDrop(event => {
      if (!active) return;
      if (event.type === 'leave') { setHovering(false); return; }
      const rect = button.current?.getBoundingClientRect();
      const inside = Boolean(rect && event.x >= rect.left && event.x < rect.right && event.y >= rect.top && event.y < rect.bottom);
      const blocked = latest.current.disabled || Boolean(document.querySelector('[role="dialog"], [role="alertdialog"]'));
      setHovering(inside && !blocked && event.type !== 'drop');
      if (event.type !== 'drop' || !inside || blocked) return;
      if (event.paths?.length !== 1) { latest.current.onError(new Error('Перетащите одну папку пространства')); return; }
      latest.current.onDrop(event.paths[0]);
    }, error => { if (active) latest.current.onError(error); })
      .then(unlisten => { if (active) stop = unlisten; else unlisten(); })
      .catch(error => { if (active) latest.current.onError(error); });
    return () => { active = false; stop?.(); };
  }, []);
  return <button tabIndex={-1} id="connect-project-button" ref={button} type="button" className={`${styles.connectButton} ${hovering && !disabled ? styles.projectDropActive : ''}`}
    disabled={disabled} onClick={onClick} title="Выберите папку или перетащите сюда одну папку пространства"><FolderPlus size={17} />Подключить пространство</button>;
}
