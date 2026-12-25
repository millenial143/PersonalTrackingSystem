import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { ChevronDown, Folder, Home } from 'lucide-react';
import type { ProjectView } from './bridge';
import { projectParents } from './hierarchy';
import { useProjectTaskDrag } from './TaskDrag';
import styles from './App.module.css';

export function ProjectTree({ projects, personalId, selectedId, disabled, onSelect, onOpenFolder, onOpenTerminal }: {
  projects: ProjectView[]; personalId?: string | null; selectedId: string; disabled: boolean;
  onSelect: (id: string) => void;
  onOpenFolder?: (id: string) => void;
  onOpenTerminal?: (id: string) => void;
}) {
  const [menu, setMenu] = useState<{ project: ProjectView; x: number; y: number; trigger: HTMLElement } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const currentMenuProject = menu && projects.find(project => project.project_id === menu.project.project_id);
  function closeMenu() { menu?.trigger.focus(); setMenu(null); }
  useEffect(() => {
    if (!menu) return;
    (menuRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)') ?? menuRef.current)?.focus();
    const dismiss = (event: PointerEvent) => { if (!menuRef.current?.contains(event.target as Node)) setMenu(null); };
    const close = () => setMenu(null);
    window.addEventListener('pointerdown', dismiss);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', close, true);
    return () => { window.removeEventListener('pointerdown', dismiss); window.removeEventListener('resize', close); window.removeEventListener('scroll', close, true); };
  }, [menu]);
  useEffect(() => { if (disabled || (menu && !currentMenuProject)) setMenu(null); }, [disabled, currentMenuProject, menu]);
  const parents = useMemo(() => projectParents(projects, personalId), [projects, personalId]);
  const children = useMemo(() => {
    const groups = new Map<string | null, ProjectView[]>();
    for (const project of projects) {
      const parent = parents.get(project.project_id) ?? null;
      const group = groups.get(parent);
      if (group) group.push(project); else groups.set(parent, [project]);
    }
    return groups;
  }, [projects, parents]);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const ancestorKey = useMemo(() => {
    const ancestors: string[] = [];
    let next = parents.get(selectedId);
    while (next) { ancestors.push(next); next = parents.get(next); }
    return JSON.stringify(ancestors);
  }, [parents, selectedId]);
  useEffect(() => {
    // Reveal a newly selected/connected child. Later manual collapse stays in effect
    // until selection or its ancestor chain changes, not merely a data refresh.
    const ancestors = JSON.parse(ancestorKey) as string[];
    if (ancestors.length) setExpanded(previous => new Set([...previous, ...ancestors]));
  }, [selectedId, ancestorKey]);
  function toggle(id: string) {
    setExpanded(previous => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id); else next.add(id);
      return next;
    });
  }
  return <><ul className={styles.treeList}>{(children.get(null) ?? []).map(project =>
    <ProjectNode key={project.project_id} project={project} children={children} personalId={personalId}
      selectedId={selectedId} disabled={disabled} onSelect={onSelect} expanded={expanded} onToggle={toggle}
      onContext={(project, x, y, trigger) => { if (!disabled) setMenu({ project, x, y, trigger }); }} />)}</ul>
    {menu && currentMenuProject && !disabled && createPortal(<div ref={menuRef} role="menu" tabIndex={-1} aria-label={`Меню проекта: ${currentMenuProject.name}`} className={styles.projectContextMenu}
      style={{ left: Math.max(8, Math.min(menu.x, window.innerWidth - 272)), top: Math.max(8, Math.min(menu.y, window.innerHeight - (onOpenTerminal ? 92 : 56))) }}
      onContextMenu={event => event.preventDefault()} onKeyDown={event => {
        if (event.key === 'Escape' || event.key === 'Tab') { event.preventDefault(); event.stopPropagation(); closeMenu(); }
        if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
          event.preventDefault();
          const items = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
          const position = items.indexOf(document.activeElement as HTMLButtonElement);
          const index = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (position + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
          items[index]?.focus();
        }
      }}>
      <button type="button" role="menuitem" disabled={!onOpenFolder || currentMenuProject.project_id === personalId || !currentMenuProject.canonical_path || currentMenuProject.availability === 'unavailable'}
        onClick={() => { const id = currentMenuProject.project_id; closeMenu(); onOpenFolder?.(id); }}>Открыть в файловом менеджере</button>
      {onOpenTerminal && <button type="button" role="menuitem" disabled={currentMenuProject.project_id === personalId || !currentMenuProject.canonical_path || currentMenuProject.availability === 'unavailable'}
        onClick={() => { const id = currentMenuProject.project_id; closeMenu(); onOpenTerminal(id); }}>Открыть терминал здесь</button>}
    </div>, document.body)}
  </>;
}

type NodeProps = {
  project: ProjectView; children: Map<string | null, ProjectView[]>; personalId?: string | null;
  selectedId: string; disabled: boolean; onSelect: (id: string) => void;
  expanded: Set<string>; onToggle: (id: string) => void;
  onContext: (project: ProjectView, x: number, y: number, trigger: HTMLElement) => void;
};
function ProjectNode(props: NodeProps) {
  const { project, children, personalId, selectedId, disabled, onSelect, expanded, onToggle, onContext } = props;
  const nested = children.get(project.project_id) ?? [];
  const open = expanded.has(project.project_id);
  const drag = useProjectTaskDrag();
  const acceptsDrop = !disabled && project.availability === 'available' && !project.project?.archived_at
    && Boolean(drag?.source && drag.source.view.task.project_id !== project.project_id);
  const [hovering, setHovering] = useState(false);
  useEffect(() => { if (!acceptsDrop) setHovering(false); }, [acceptsDrop]);
  return <li>
    <div className={`${styles.treeProjectRow} ${acceptsDrop && hovering ? styles.projectDropTarget : ''}`}
      onDragOver={event => {
        if (!acceptsDrop) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'move';
        setHovering(true);
      }}
      onDragLeave={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setHovering(false); }}
      onDrop={event => {
        if (!acceptsDrop) return;
        event.preventDefault();
        event.stopPropagation();
        setHovering(false);
        drag?.dropOnProject(project.project_id);
      }}>
      {nested.length > 0 ? <button type="button" className={styles.treeToggle} aria-expanded={open} aria-label={`${open ? 'Свернуть' : 'Развернуть'} проект: ${project.name}`} onClick={() => onToggle(project.project_id)}><ChevronDown size={14} className={open ? '' : styles.chevronClosed} /></button> : <span className={styles.treeSpacer} />}
      <button type="button" className={`${styles.projectButton} ${project.project_id === selectedId ? styles.selected : ''}`}
        aria-label={project.name} aria-current={project.project_id === selectedId ? 'page' : undefined}
        aria-haspopup="menu"
        onContextMenu={event => { event.preventDefault(); onContext(project, event.clientX, event.clientY, event.currentTarget); }}
        onKeyDown={event => { if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) { event.preventDefault(); const rect = event.currentTarget.getBoundingClientRect(); onContext(project, rect.left, rect.bottom, event.currentTarget); } }}
        disabled={disabled} onClick={() => onSelect(project.project_id)}>
        {project.project_id === personalId ? <Home size={17} /> : <Folder size={17} />}<span>{project.name}</span>
        {project.availability !== 'available' && <span className={styles.unavailableMark} aria-label="Недоступен для записи">!</span>}
      </button>
    </div>
    {open && nested.length > 0 && <div className={styles.treeBranch}>
      <ul className={styles.treeList}>{nested.map(child => <ProjectNode key={child.project_id} {...props} project={child} />)}</ul>
    </div>}
  </li>;
}
