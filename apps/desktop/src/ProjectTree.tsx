import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { BookOpen, Briefcase, ChevronDown, Code, Folder, Heart, Home, Star } from 'lucide-react';
import type { ProjectView } from './bridge';
import { projectParents } from './hierarchy';
import { useProjectTaskDrag } from './TaskDrag';
import { placeSpace, readSpaceLayout, saveSpaceLayout } from './spaceLayout';
import styles from './App.module.css';
import picker from './SpaceIconPicker.module.css';

const iconColumns = 4;
const spaceIcons = [
  { id: 'folder', title: 'Папка', Icon: Folder },
  { id: 'home', title: 'Дом', Icon: Home },
  { id: 'case', title: 'Работа', Icon: Briefcase },
  { id: 'book', title: 'Книга', Icon: BookOpen },
  { id: 'code', title: 'Код', Icon: Code },
  { id: 'heart', title: 'Сердце', Icon: Heart },
  { id: 'star', title: 'Звезда', Icon: Star },
];

type SpaceDrag = {
  source: string | null;
  canPlace: (id: string) => boolean;
  start: (id: string) => void;
  place: (id: string, after: boolean) => void;
  clear: () => void;
};

export function ProjectTree({ projects, personalId, selectedId, disabled, onSelect, onOpenFolder, onOpenTerminal, terminalActions, onRunTerminalAction }: {
  projects: ProjectView[]; personalId?: string | null; selectedId: string; disabled: boolean;
  onSelect: (id: string) => void;
  onOpenFolder?: (id: string) => void;
  onOpenTerminal?: (id: string) => void;
  terminalActions?: readonly { id: string; name: string }[];
  onRunTerminalAction?: (projectId: string, actionId: string) => void;
}) {
  const [menu, setMenu] = useState<{ project: ProjectView; x: number; y: number; trigger: HTMLElement } | null>(null);
  const [pickingIcon, setPickingIcon] = useState(false);
  const [layout, setLayout] = useState(readSpaceLayout);
  const [source, setSource] = useState<string | null>(null);
  useEffect(() => { saveSpaceLayout(layout); }, [layout]);
  useEffect(() => { if (disabled) setSource(null); }, [disabled]);
  const menuRef = useRef<HTMLDivElement>(null);
  const currentMenuProject = menu && projects.find(project => project.project_id === menu.project.project_id);
  function closeMenu() { menu?.trigger.focus(); setMenu(null); }
  useEffect(() => {
    if (!menu) return;
    (menuRef.current?.querySelector<HTMLButtonElement>(pickingIcon ? '[aria-checked="true"]' : 'button:not(:disabled)') ?? menuRef.current)?.focus();
    const dismiss = (event: PointerEvent) => { if (!menuRef.current?.contains(event.target as Node)) setMenu(null); };
    const close = () => setMenu(null);
    const scroll = (event: Event) => { if (!(event.target instanceof Node && menuRef.current?.contains(event.target))) close(); };
    window.addEventListener('pointerdown', dismiss);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', scroll, true);
    return () => { window.removeEventListener('pointerdown', dismiss); window.removeEventListener('resize', close); window.removeEventListener('scroll', scroll, true); };
  }, [menu, pickingIcon]);
  useEffect(() => { if (disabled || (menu && !currentMenuProject)) setMenu(null); }, [disabled, currentMenuProject, menu]);
  const parents = useMemo(() => projectParents(projects, personalId), [projects, personalId]);
  const children = useMemo(() => {
    const groups = new Map<string | null, ProjectView[]>();
    for (const project of projects) {
      const parent = parents.get(project.project_id) ?? null;
      const group = groups.get(parent);
      if (group) group.push(project); else groups.set(parent, [project]);
    }
    const ranks = new Map(layout.order.map((id, index) => [id, index]));
    for (const group of groups.values()) {
      group.sort((a, b) => (ranks.get(a.project_id) ?? Number.MAX_SAFE_INTEGER) - (ranks.get(b.project_id) ?? Number.MAX_SAFE_INTEGER));
    }
    return groups;
  }, [projects, parents, layout.order]);
  const spaceDrag: SpaceDrag = {
    source,
    canPlace: id => !disabled && source !== null && source !== id && parents.has(source) && parents.get(source) === parents.get(id),
    start: setSource,
    clear: () => setSource(null),
    place(id, after) {
      setSource(null);
      if (!source || !spaceDrag.canPlace(id)) return;
      const siblings = children.get(parents.get(id) ?? null) ?? [];
      setLayout(previous => ({ ...previous, order: placeSpace(previous.order, siblings.map(space => space.project_id), source, id, after) }));
    },
  };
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
      selectedId={selectedId} disabled={disabled} onSelect={onSelect} expanded={expanded} onToggle={toggle} icons={layout.icons} spaceDrag={spaceDrag}
      onContext={(project, x, y, trigger) => { if (!disabled) { setPickingIcon(false); setMenu({ project, x, y, trigger }); } }} />)}</ul>
    {menu && currentMenuProject && !disabled && createPortal(<div ref={menuRef} role="menu" tabIndex={-1} aria-label={`${pickingIcon ? 'Иконка' : 'Меню'} пространства: ${currentMenuProject.name}`} className={pickingIcon ? `${styles.projectContextMenu} ${picker.grid}` : styles.projectContextMenu}
      style={{ left: Math.max(8, Math.min(menu.x, window.innerWidth - (pickingIcon ? 180 : 272))), top: Math.max(8, Math.min(menu.y, window.innerHeight - (pickingIcon ? 100 : (onOpenTerminal ? 125 : 89) + (terminalActions?.length ?? 0) * 36))), maxHeight: 'calc(100vh - 16px)', overflowY: 'auto' }}
      onContextMenu={event => event.preventDefault()} onKeyDown={event => {
        if (event.key === 'Escape' || event.key === 'Tab') { event.preventDefault(); event.stopPropagation(); closeMenu(); }
        if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key) || (pickingIcon && ['ArrowLeft', 'ArrowRight'].includes(event.key))) {
          event.preventDefault();
          const items = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
          const position = items.indexOf(document.activeElement as HTMLButtonElement);
          let step = event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 1;
          if (pickingIcon && ['ArrowUp', 'ArrowDown'].includes(event.key)) {
            step = position < iconColumns ? iconColumns : -iconColumns;
            if (position + step >= items.length) step = 0;
          }
          const index = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (position + step + items.length) % items.length;
          items[index]?.focus();
        }
      }}>
      {pickingIcon ? spaceIcons.map(({ id, title, Icon }) => <button tabIndex={-1} key={id} type="button" role="menuitemradio" aria-label={title} title={title}
        aria-checked={(layout.icons[currentMenuProject.project_id] ?? (currentMenuProject.project_id === personalId ? 'home' : 'folder')) === id}
        onClick={() => {
          setLayout(previous => ({ ...previous, icons: { ...previous.icons, [currentMenuProject.project_id]: id } }));
          closeMenu();
        }}><Icon size={18} aria-hidden="true" /></button>) : <>
      <button tabIndex={-1} type="button" role="menuitem" disabled={!onOpenFolder || currentMenuProject.project_id === personalId || !currentMenuProject.canonical_path || currentMenuProject.availability === 'unavailable'}
        onClick={() => { const id = currentMenuProject.project_id; closeMenu(); onOpenFolder?.(id); }}>Открыть в файловом менеджере</button>
      {onOpenTerminal && <button tabIndex={-1} type="button" role="menuitem" disabled={currentMenuProject.project_id === personalId || !currentMenuProject.canonical_path || currentMenuProject.availability === 'unavailable'}
        onClick={() => { const id = currentMenuProject.project_id; closeMenu(); onOpenTerminal(id); }}>Открыть терминал здесь</button>}
      {onRunTerminalAction && terminalActions?.map(action => <button tabIndex={-1} key={action.id} type="button" role="menuitem"
        disabled={currentMenuProject.project_id === personalId || !currentMenuProject.canonical_path || currentMenuProject.availability === 'unavailable'}
        onClick={() => { const id = currentMenuProject.project_id; closeMenu(); onRunTerminalAction(id, action.id); }}>{action.name}</button>)}
      <button tabIndex={-1} type="button" role="menuitem" aria-haspopup="menu" onClick={() => setPickingIcon(true)}>Выбрать иконку</button>
      </>}
    </div>, document.body)}
  </>;
}

type NodeProps = {
  project: ProjectView; children: Map<string | null, ProjectView[]>; personalId?: string | null;
  selectedId: string; disabled: boolean; onSelect: (id: string) => void;
  icons: Record<string, string>; spaceDrag: SpaceDrag;
  expanded: Set<string>; onToggle: (id: string) => void;
  onContext: (project: ProjectView, x: number, y: number, trigger: HTMLElement) => void;
};
function ProjectNode(props: NodeProps) {
  const { project, children, personalId, selectedId, disabled, onSelect, expanded, onToggle, onContext, icons, spaceDrag } = props;
  const Icon = spaceIcons.find(icon => icon.id === icons[project.project_id])?.Icon ?? (project.project_id === personalId ? Home : Folder);
  const nested = children.get(project.project_id) ?? [];
  const open = expanded.has(project.project_id);
  const drag = useProjectTaskDrag();
  const acceptsDrop = !disabled && project.availability === 'available' && !project.project?.archived_at
    && Boolean(drag?.source && drag.source.view.task.project_id !== project.project_id);
  const [hovering, setHovering] = useState(false);
  const [spacePlacement, setSpacePlacement] = useState<'before' | 'after' | null>(null);
  const acceptsSpace = spaceDrag.canPlace(project.project_id);
  useEffect(() => { if (!acceptsSpace) setSpacePlacement(null); }, [acceptsSpace]);
  useEffect(() => { if (!acceptsDrop) setHovering(false); }, [acceptsDrop]);
  return <li>
    <div className={`${styles.treeProjectRow} ${acceptsDrop && hovering ? styles.projectDropTarget : ''} ${spacePlacement === 'before' ? styles.spaceBefore : spacePlacement === 'after' ? styles.spaceAfter : ''}`}
      onDragOver={event => {
        if (acceptsSpace) {
          event.preventDefault();
          event.dataTransfer.dropEffect = 'move';
          const rect = event.currentTarget.getBoundingClientRect();
          setSpacePlacement(event.clientY < rect.top + rect.height / 2 ? 'before' : 'after');
          return;
        }
        if (!acceptsDrop) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'move';
        setHovering(true);
      }}
      onDragLeave={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) { setHovering(false); setSpacePlacement(null); } }}
      onDrop={event => {
        if (acceptsSpace) {
          event.preventDefault();
          event.stopPropagation();
          const rect = event.currentTarget.getBoundingClientRect();
          spaceDrag.place(project.project_id, event.clientY >= rect.top + rect.height / 2);
          setSpacePlacement(null);
          return;
        }
        if (!acceptsDrop) return;
        event.preventDefault();
        event.stopPropagation();
        setHovering(false);
        drag?.dropOnProject(project.project_id);
      }}>
      <button tabIndex={-1} type="button" className={`${styles.projectButton} ${project.project_id === selectedId ? styles.selected : ''}`}
        title={project.name} aria-label={project.name} aria-current={project.project_id === selectedId ? 'page' : undefined}
        aria-haspopup="menu"
        draggable={!disabled}
        onDragStart={event => {
          if (disabled) { event.preventDefault(); return; }
          event.dataTransfer.effectAllowed = 'move';
          event.dataTransfer.setData('application/x-pts-space', project.project_id);
          spaceDrag.start(project.project_id);
        }}
        onDragEnd={spaceDrag.clear}
        onContextMenu={event => { event.preventDefault(); onContext(project, event.clientX, event.clientY, event.currentTarget); }}
        onKeyDown={event => { if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) { event.preventDefault(); const rect = event.currentTarget.getBoundingClientRect(); onContext(project, rect.left, rect.bottom, event.currentTarget); } }}
        disabled={disabled} onClick={() => onSelect(project.project_id)}>
        <Icon size={17} aria-hidden="true" /><span>{project.name}</span>
        {project.availability !== 'available' && <span className={styles.unavailableMark} aria-label="Недоступен для записи">!</span>}
      </button>
      {nested.length > 0 ? <button tabIndex={-1} type="button" className={styles.treeToggle} aria-expanded={open} aria-label={`${open ? 'Свернуть' : 'Развернуть'} пространство: ${project.name}`} onClick={() => onToggle(project.project_id)}><ChevronDown size={14} className={open ? '' : styles.chevronClosed} /></button> : <span className={styles.treeSpacer} />}
    </div>
    {open && nested.length > 0 && <div className={styles.treeBranch}>
      <ul className={styles.treeList}>{nested.map(child => <ProjectNode key={child.project_id} {...props} project={child} />)}</ul>
    </div>}
  </li>;
}
