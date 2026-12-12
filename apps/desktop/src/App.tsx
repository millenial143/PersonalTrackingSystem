import { useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, Ref } from 'react';
import { QueryClient, QueryClientProvider, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import * as Collapsible from '@radix-ui/react-collapsible';
import * as Dialog from '@radix-ui/react-dialog';
import { CalendarDays, Check, ChevronDown, Folder, ListTodo, Plus, RefreshCw, Settings, Sun, X } from 'lucide-react';
import { bootstrap, chooseProjectFolder, connectProject, createTask, isDesktop, normalizeError, openProjectFolder, reorderTask, updateTask } from './bridge';
import type { ApiError, ProjectView, TaskView } from './bridge';
import type { ProjectsListResult, ReorderTask } from '../../../packages/contracts';
import styles from './App.module.css';
import { AgentSettingsDialog } from './AgentSettings';
import { ProjectTree } from './ProjectTree';
import { TaskCard, type TaskCardHandle } from './TaskCard';
import { useProjectTasks } from './taskQueries';
import { useTaskPageSize } from './TaskDisplaySettings';
import { taskCategory } from './taskActivity';
import { completedNewestFirst, projectRootTasks, TaskList, type Placement } from './TaskList';
import { DashboardView, overviewNames, type Overview, type OverviewFilters } from './DashboardView';
import { ApplicationSettingsDialog, DatabaseWorkspace, type DatabaseSession } from './DatabaseSettings';
import { DiscardDialog, ProjectInstructions } from './ProjectInstructions';
import { ProjectDropButton } from './ProjectDropButton';

export function createQueryClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false, refetchOnWindowFocus: true }, mutations: { retry: false } } });
}
const client = createQueryClient();
export function App() { return <QueryClientProvider client={client}><DatabaseWorkspace>{session => <Tracker key={session.database.context} databaseSession={session} />}</DatabaseWorkspace></QueryClientProvider>; }

function ErrorMessage({ error, retry, context = 'task' }: { error: unknown; retry?: () => void; context?: 'task' | 'project' | 'order' }) {
  const detail = normalizeError(error);
  return <div className={styles.error} role="alert">
    <strong>{detail.code === 'CONFLICT' ? context === 'project' ? 'Конфликт подключения проекта' : context === 'order' ? 'Порядок задач уже изменился' : 'Задача уже изменилась' : 'Не удалось выполнить действие'}</strong>
    <p>{detail.message}</p>
    {detail.code === 'CONFLICT' && <p>{context === 'project' ? 'Проверьте выбранную папку и путь уже подключённого проекта.' : 'Обновите список и повторите действие с актуальной версией. Ваши изменения не были записаны поверх другой версии.'}</p>}
    {Object.entries(detail.field_errors).map(([field, message]) => <p key={field}>{message}</p>)}
    {retry && <button type="button" className={styles.textButton} onClick={retry}>Обновить задачи</button>}
  </div>;
}

export function Tracker({ databaseSession }: { databaseSession?: DatabaseSession } = {}) {
  const queryClient = useQueryClient();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [overview, setOverview] = useState<Overview | null>('today');
  const [overviewFilters, setOverviewFilters] = useState<OverviewFilters>({ done: false, canceled: false, archived: false });
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [notice, setNotice] = useState('');
  const [recentCreated, setRecentCreated] = useState<TaskView | null>(null);
  const [completedOpen, setCompletedOpen] = useState(false);
  const [inactiveOpen, setInactiveOpen] = useState(false);
  const [ideaOpen, setIdeaOpen] = useState(false);
  const activeSize = useTaskPageSize('active'), inactiveSize = useTaskPageSize('inactive'), ideaSize = useTaskPageSize('idea'), completedSize = useTaskPageSize('completed');
  const [visiblePages, setVisiblePages] = useState({ key: '', active: 1, inactive: 1, idea: 1, completed: 1 });
  const [connectOpen, setConnectOpen] = useState(false);
  const [agentOpen, setAgentOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [cardBusy, setCardBusy] = useState(false);
  const [activeListBusy, setActiveListBusy] = useState(false);
  const [inactiveListBusy, setInactiveListBusy] = useState(false);
  const [ideaListBusy, setIdeaListBusy] = useState(false);
  const [completedListBusy, setCompletedListBusy] = useState(false);
  const [projectActionError, setProjectActionError] = useState<unknown>(null);
  const [databaseNavigation, setDatabaseNavigation] = useState<{ action: () => void } | null>(null);
  const [openedTask, setOpenedTask] = useState<TaskView | null>(null);
  const projectScroll = useRef(new Map<string, number>());
  const returnTaskId = useRef<string | null>(null);
  const cardNavigation = useRef<TaskCardHandle>(null);
  const titleRef = useRef<HTMLInputElement>(null);
  const createAttempts = useRef(new Map<string, string>());
  const updateAttempts = useRef(new Map<string, string>());
  const reorderAttempts = useRef(new Map<string, string>());
  const dropAttempts = useRef(new Map<string, string>());
  const projects = useQuery({ queryKey: ['projects'], queryFn: bootstrap, enabled: isDesktop, refetchInterval: 2000, refetchIntervalInBackground: false });
  const visibleProjects = useMemo(() => projects.data?.projects.filter(project => project.availability !== 'unavailable') ?? [], [projects.data]);
  const selected = visibleProjects.find(project => project.project_id === selectedId)
    ?? visibleProjects.find(project => project.project_id === projects.data?.personal_project_id)
    ?? visibleProjects[0];
  useEffect(() => {
    // Pin the chosen fallback, so a restored folder does not steal focus or a draft.
    if (projects.data && selectedId !== (selected?.project_id ?? null)) setSelectedId(selected?.project_id ?? null);
  }, [projects.data, selectedId, selected?.project_id]);
  const creationProject = overview ? projects.data?.projects.find(project => project.project_id === projects.data?.personal_project_id) : selected;
  const projectId = creationProject?.project_id ?? '';
  const listContext = overview ? `overview:${overview}` : projectId;
  const title = drafts[projectId] ?? '';
  const titleTooLong = Array.from(title.trim()).length > 300;
  const tasksKey = ['tasks', projectId];
  const tasks = useProjectTasks(projectId, !overview);
  const views = useMemo(() => tasks.data?.pages.flatMap(page => page.tasks) ?? [], [tasks.data]);
  const roots = projectRootTasks(views, Boolean(tasks.data) && !tasks.hasNextPage && !tasks.error);
  const active = roots.filter(view => taskCategory(view.task) === 'active');
  const inactive = roots.filter(view => taskCategory(view.task) === 'inactive');
  const ideas = roots.filter(view => taskCategory(view.task) === 'idea');
  const completed = completedNewestFirst(roots.filter(view => taskCategory(view.task) === 'completed'));
  const pageKey = `${projectId}:${activeSize}:${inactiveSize}:${ideaSize}:${completedSize}`;
  const pages = visiblePages.key === pageKey ? visiblePages : { key: pageKey, active: 1, inactive: 1, idea: 1, completed: 1 };
  const activeLimit = pages.active * activeSize;
  const inactiveLimit = pages.inactive * inactiveSize;
  const ideaLimit = pages.idea * ideaSize;
  const completedLimit = pages.completed * completedSize;
  const completeProject = Boolean(tasks.data) && !tasks.hasNextPage && !tasks.error;
  // Fill the visible root quota even when raw pages contain only subtasks.
  // Completed order is global, so wait for all pages before showing that section.
  useEffect(() => {
    if (!overview && !openedTask && tasks.hasNextPage && !tasks.isFetching && !tasks.error && (completedOpen || inactiveOpen || ideaOpen || active.length <= activeLimit)) void tasks.fetchNextPage();
  }, [overview, openedTask, completedOpen, inactiveOpen, ideaOpen, active.length, activeLimit, tasks.hasNextPage, tasks.isFetching, tasks.error, tasks.fetchNextPage]);
  function showNext(section: 'active' | 'inactive' | 'idea' | 'completed') {
    setVisiblePages({ ...pages, [section]: pages[section] + 1 });
  }
  const canWrite = creationProject?.availability === 'available' && !creationProject.project?.archived_at;
  const pageOrderEtag = tasks.data?.pages[0]?.order_etag ?? null;
  const orderEtag = !tasks.error && tasks.data?.pages.every(page => page.order_etag === pageOrderEtag) ? pageOrderEtag : null;
  const diagnostics = [...new Map([...(selected?.diagnostics ?? []), ...(tasks.data?.pages.flatMap(page => page.diagnostics) ?? [])].map(item => [`${item.path}:${item.code}:${item.message}`, item])).values()];

  async function refresh() {
    setNotice('');
    await projects.refetch();
    await queryClient.resetQueries({ queryKey: tasksKey, exact: true });
    await queryClient.resetQueries({ queryKey: ['dashboard'] });
  }
  const create = useMutation({
    mutationFn: (attempt: { projectId: string; title: string; requestId: string }) => createTask(attempt.projectId, attempt.title, attempt.requestId),
    onSuccess: async (saved, attempt) => {
      setDrafts(previous => ({ ...previous, [attempt.projectId]: '' }));
      createAttempts.current.delete(JSON.stringify([attempt.projectId, attempt.title]));
      setRecentCreated(overview ? saved : null);
      setNotice(saved.index_pending ? 'Задача сохранена. Список обновляется.' : 'Задача добавлена.');
      await queryClient.resetQueries({ queryKey: ['tasks', attempt.projectId], exact: true });
      await queryClient.invalidateQueries({ queryKey: ['dashboard'] });
      titleRef.current?.focus();
    },
  });
  const changeStatus = useMutation({
    mutationFn: ({ view, done, requestId }: { view: TaskView; done: boolean; requestId: string }) => updateTask(view, done, requestId),
    onSuccess: async (saved, { view, done }) => {
      updateAttempts.current.delete(`${view.task.project_id}:${view.task.id}:${view.etag}:${done}`);
      setNotice(saved.task.status === 'done' ? 'Задача завершена.' : 'Задача возвращена в работу.');
      await queryClient.resetQueries({ queryKey: ['tasks', view.task.project_id], exact: true });
      await queryClient.invalidateQueries({ queryKey: ['dashboard'] });
    },
  });
  const changeOrder = useMutation({
    mutationFn: (attempt: ReorderTask) => reorderTask(attempt),
    onSuccess: async (_, attempt) => {
      const { request_id: _requestId, ...request } = attempt;
      reorderAttempts.current.delete(JSON.stringify(request));
      setNotice('Порядок задач сохранён.');
      await queryClient.resetQueries({ queryKey: ['tasks', attempt.project_id], exact: true });
      requestAnimationFrame(() => document.getElementById(`task-drag-${attempt.task_id}`)?.focus({ preventScroll: true }));
    },
  });
  function connectedProject(project: ProjectView) {
    queryClient.setQueryData<ProjectsListResult>(['projects'], previous => previous ? { ...previous, projects: [...previous.projects.filter(item => item.project_id !== project.project_id), project] } : undefined);
    selectProject(project.project_id);
    void queryClient.invalidateQueries({ queryKey: ['projects'] });
  }
  const dropConnect = useMutation({
    mutationFn: ({ path, requestId }: { path: string; requestId: string }) => connectProject(path, requestId),
    onSuccess: (project, attempt) => { dropAttempts.current.delete(attempt.path); connectedProject(project); },
  });
  const openFolder = useMutation({ mutationFn: openProjectFolder });
  const operationsPending = create.isPending || changeStatus.isPending || changeOrder.isPending || cardBusy || activeListBusy || inactiveListBusy || ideaListBusy || completedListBusy || dropConnect.isPending;
  const databaseBlocked = Boolean(databaseSession?.observed || databaseSession?.error);
  const writing = operationsPending || databaseBlocked;
  function moveTask(view: TaskView, target: TaskView, placement: Placement, expectedOrderEtag: string) {
    if (writing || !canWrite || !orderEtag || view.task.project_id !== projectId || target.task.project_id !== projectId || view.task.id === target.task.id || taskCategory(view.task) !== taskCategory(target.task)) return;
    const request = { project_id: projectId, task_id: view.task.id, target_task_id: target.task.id, placement, expected_order_etag: expectedOrderEtag };
    const key = JSON.stringify(request);
    const requestId = reorderAttempts.current.get(key) ?? crypto.randomUUID();
    reorderAttempts.current.set(key, requestId);
    setNotice(''); create.reset(); changeStatus.reset();
    changeOrder.mutate({ ...request, request_id: requestId });
  }

  function openTask(view: TaskView) {
    projectScroll.current.set(listContext, window.scrollY);
    returnTaskId.current = view.task.id;
    setOpenedTask(view);
  }
  function restoreProjectList(id: string, restoreTaskFocus = true) {
    requestAnimationFrame(() => {
      const taskButton = restoreTaskFocus && returnTaskId.current ? document.getElementById(`task-open-${returnTaskId.current}`) : null;
      (taskButton ?? titleRef.current)?.focus({ preventScroll: true });
      window.scrollTo({ top: projectScroll.current.get(id) ?? 0 });
    });
  }
  function requestPageChange(action: () => void) {
    if (cardNavigation.current) cardNavigation.current.requestLeave(action); else action();
  }
  function droppedProject(path: string) {
    if (writing || projects.isPending) return;
    setProjectActionError(null); dropConnect.reset();
    requestPageChange(() => {
      setOpenedTask(null);
      const requestId = dropAttempts.current.get(path) ?? crypto.randomUUID();
      dropAttempts.current.set(path, requestId);
      dropConnect.mutate({ path, requestId });
    });
  }
  function requestDatabaseChange(action: () => void) {
    if (operationsPending) return;
    requestPageChange(() => {
      if (Object.values(drafts).some(value => value.trim())) setDatabaseNavigation({ action });
      else action();
    });
  }
  function selectProject(id: string) {
    requestPageChange(() => {
      setOpenedTask(null);
      setSelectedId(id);
      setOverview(null);
      setNotice('');
      setRecentCreated(null);
      create.reset();
      changeStatus.reset();
      changeOrder.reset();
      setCompletedOpen(false);
      setInactiveOpen(false);
    });
  }
  function selectOverview(next: Overview) {
    requestPageChange(() => { setOpenedTask(null); setOverview(next); setNotice(''); setRecentCreated(null); create.reset(); changeStatus.reset(); changeOrder.reset(); });
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    const trimmed = title.trim();
    if (!trimmed || titleTooLong || writing || !canWrite) return;
    const key = JSON.stringify([projectId, trimmed]);
    const requestId = createAttempts.current.get(key) ?? crypto.randomUUID();
    createAttempts.current.set(key, requestId);
    const attempt = { projectId, title: trimmed, requestId };
    setNotice('');
    changeStatus.reset();
    create.mutate(attempt);
  }
  function toggle(view: TaskView) {
    const owner = projects.data?.projects.find(project => project.project_id === view.task.project_id);
    if (writing || owner?.availability !== 'available' || owner.project?.archived_at || view.availability !== 'available') return;
    setNotice('');
    create.reset();
    const done = view.task.status !== 'done' && view.task.status !== 'canceled';
    if (done && !(view.task.outcome ?? '').trim()) { openTask(view); return; }
    const key = `${view.task.project_id}:${view.task.id}:${view.etag}:${done}`;
    const requestId = updateAttempts.current.get(key) ?? crypto.randomUUID();
    updateAttempts.current.set(key, requestId);
    changeStatus.mutate({ view, done, requestId });
  }
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.ctrlKey && event.key.toLowerCase() === 'n' && !document.querySelector('[role="dialog"], [role="alertdialog"]')) {
        event.preventDefault();
        requestPageChange(() => { setOpenedTask(null); requestAnimationFrame(() => titleRef.current?.focus()); });
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  if (!isDesktop) return <main className={styles.browserWarning}><h1>Откройте настольное приложение</h1><p>Задачи доступны в окне Tauri. Запустите приложение через <code>npm run tauri:dev</code>.</p></main>;

  return <div className={styles.app}>
    <aside className={styles.sidebar} aria-label="Проекты">
      <div className={styles.brand}><span className={styles.brandMark}><Check size={20} /></span><span>Personal Tracking System</span></div>
      <nav className={styles.overviewNav} aria-label="Общие представления">
        {([['today', Sun], ['upcoming', CalendarDays], ['all', ListTodo]] as const).map(([view, Icon]) => <button key={view} type="button" className={`${styles.projectButton} ${overview === view ? styles.selected : ''}`} aria-current={overview === view ? 'page' : undefined} disabled={writing} onClick={() => selectOverview(view)}><Icon size={18} /><span>{overviewNames[view]}</span></button>)}
      </nav>
      <div className={styles.navHeader}><span>Мои проекты</span><span className={styles.count}>{visibleProjects.length}</span></div>
      <nav className={styles.projectList} aria-label="Список проектов">
        <ProjectTree projects={visibleProjects} personalId={projects.data?.personal_project_id} selectedId={openedTask?.task.project_id ?? (overview ? '' : projectId)} disabled={writing}
          onSelect={selectProject} onOpenFolder={id => { setProjectActionError(null); openFolder.mutate(id); }} />
      </nav>
      <ProjectDropButton disabled={writing || projects.isPending} onClick={() => requestPageChange(() => { setOpenedTask(null); setConnectOpen(true); })} onDrop={droppedProject} onError={setProjectActionError} />
      <button type="button" className={styles.connectButton} disabled={writing} onClick={() => setAgentOpen(true)}><Settings size={17} />Настройки агента</button>
      {databaseSession && <button type="button" className={styles.connectButton} disabled={operationsPending} onClick={() => setSettingsOpen(true)}><Settings size={17} />Настройки приложения</button>}
      <div className={styles.sidebarFooter}><span className={styles.localDot} />На вашем устройстве</div>
    </aside>
    <main className={styles.main}>
      {Boolean(projectActionError) && <ErrorMessage error={projectActionError} context="project" />}
      {openFolder.error && <ErrorMessage error={openFolder.error} context="project" />}
      {dropConnect.error && <ErrorMessage error={dropConnect.error} context="project" />}
      {dropConnect.isPending && <p role="status" className={styles.notice}>Подключаем папку проекта…</p>}
      {databaseBlocked && <div role="alert" className={styles.warning}>
        <strong>{databaseSession?.observed ? 'В другом окне выбрана другая база' : 'Выбранная база недоступна'}</strong>
        <p>Ваш открытый текст сохранён в окне. Запись приостановлена, чтобы изменения не попали в другую базу.</p>
        {databaseSession?.observed ? <button type="button" className={styles.secondary} onClick={() => requestDatabaseChange(() => { if (databaseSession.observed) void databaseSession.adopt(databaseSession.observed); })}>Открыть выбранную базу в этом окне</button> : <button type="button" className={styles.secondary} onClick={() => setSettingsOpen(true)}>Выбрать базу…</button>}
      </div>}
      {openedTask ? <OpenTaskCard key={`${openedTask.task.project_id}:${openedTask.task.id}`} view={openedTask}
        project={projects.data?.projects.find(project => project.project_id === openedTask.task.project_id)} navigationRef={cardNavigation} timezone={timezone} blocked={databaseBlocked} onBusyChange={setCardBusy} backLabel={overview ? `Назад: ${overviewNames[overview]}` : undefined}
        onNavigate={next => {
          const originalVisible = visibleProjects.some(project => project.project_id === openedTask.task.project_id);
          if (!next && originalVisible && !overview) setSelectedId(openedTask.task.project_id);
          setOpenedTask(next);
          if (!next) restoreProjectList(overview ? listContext : originalVisible ? openedTask.task.project_id : projectId, Boolean(overview) || originalVisible);
        }} /> : <>
      <header className={styles.header}>
        <div><p className={styles.eyebrow}>{overview ? 'ОБЩИЙ ОБЗОР' : 'ПРОЕКТ'}</p><h1>{overview ? overviewNames[overview] : selected?.name ?? 'Ваши задачи'}</h1></div>
        <button id="refresh-tasks-button" type="button" className={styles.iconButton} aria-label="Обновить задачи" title="Обновить задачи" disabled={writing || projects.isFetching || tasks.isFetching} onClick={() => { changeStatus.reset(); changeOrder.reset(); void refresh(); }}><RefreshCw size={18} className={projects.isFetching || tasks.isFetching ? styles.spinning : ''} /></button>
      </header>
      <p className={styles.subtitle}>{overview ? 'Задачи всех проектов и личные дела. Новые задачи добавляются в «Личное».' : 'Запишите следующий шаг. Остальное можно добавить позже.'}</p>
      {!overview && selected && selected.project_id !== projects.data?.personal_project_id && <ProjectInstructions key={selected.project_id} projectId={selected.project_id} projectName={selected.name} disabled={writing} />}
      {projects.isPending && <p role="status" className={styles.loading}>Открываем локальные проекты…</p>}
      {projects.error && <ErrorMessage error={projects.error} retry={() => void refresh()} />}
      {!projects.isPending && !selected && <div className={styles.empty}><h3>Нет доступных проектов</h3><p>Подключите папку проекта или восстановите доступ к диску. Доступные проекты появятся автоматически.</p></div>}
      {(overview || selected) && <>
        {!overview && selected && selected.availability !== 'available' && <div className={styles.warning} role="status">{selected.availability === 'read_only' ? 'Папка проекта доступна только для чтения.' : 'Нет доступа к папке проекта. Проверьте подключение диска и обновите список.'}</div>}
        {creationProject && creationProject.availability !== 'unavailable' && <form onSubmit={submit} className={styles.quickAdd} aria-label="Создание задачи">
          <Plus size={20} aria-hidden="true" />
          <input id="task-title" ref={titleRef} aria-label="Название задачи" placeholder="Что нужно сделать?" aria-invalid={titleTooLong} aria-describedby={titleTooLong ? "title-error" : undefined} value={title} disabled={writing || !canWrite} onChange={event => { setDrafts(previous => ({ ...previous, [projectId]: event.target.value })); create.reset(); }} onKeyDown={event => { if (event.key === 'Escape') { setDrafts(previous => ({ ...previous, [projectId]: '' })); create.reset(); titleRef.current?.blur(); } }} />
          <button id="create-task-button" type="submit" disabled={!title.trim() || titleTooLong || writing || !canWrite}>{create.isPending ? 'Сохраняем…' : 'Добавить задачу'}</button>
        </form>}
        {titleTooLong && <p id="title-error" role="alert" className={styles.fieldError}>Название не должно превышать 300 символов.</p>}
        {create.error && <ErrorMessage error={create.error} />}
        {changeStatus.error && <ErrorMessage error={changeStatus.error} retry={() => { changeStatus.reset(); void refresh(); }} />}
        {changeOrder.error && <>
          <ErrorMessage error={changeOrder.error} context="order" retry={() => { changeOrder.reset(); void refresh(); }} />
          {normalizeError(changeOrder.error).retryable && normalizeError(changeOrder.error).code !== 'CONFLICT' && changeOrder.variables?.project_id === projectId && <button type="button" className={styles.secondary} disabled={writing || !canWrite} onClick={() => changeOrder.variables && changeOrder.mutate(changeOrder.variables)}>Повторить перемещение</button>}
        </>}
        {!overview && tasks.error && <ErrorMessage error={tasks.error} retry={() => void refresh()} />}
        <p className={styles.notice} id="operation-result" role="status" aria-live="polite">{notice || ' '}{overview && recentCreated && <>{' '}<button className={styles.textButton} type="button" disabled={writing} onClick={() => openTask(recentCreated)}>Открыть добавленную задачу</button></>}</p>
        {overview ? projects.data && <DashboardView view={overview} filters={overviewFilters} onFilters={setOverviewFilters} projects={projects.data?.projects ?? []} timezone={timezone} disabled={writing} onOpen={openTask} onToggle={toggle} /> : <>
        <p id="task-order-help" className={styles.agentHint}>Порядок: перетащите за ⋮⋮ или нажмите Alt + ↑ / ↓ на этой кнопке. Номер показывает позицию в проекте.</p>
        <section aria-labelledby="active-heading" className={styles.taskSection}>
          <div className={styles.sectionHeading}><h2 id="active-heading">Нужно сделать</h2><span className={styles.count}>{active.length}</span></div>
          {tasks.isPending ? <p role="status" className={styles.loading}>Загружаем задачи…</p> : active.length === 0 && !tasks.error ? <div className={styles.empty}><div className={styles.emptyIcon}><Check size={25} /></div><h3>{tasks.hasNextPage ? 'На загруженных страницах нет открытых задач верхнего уровня' : (inactive.length || ideas.length) ? 'Нет активных задач верхнего уровня' : completed.length ? 'Все задачи верхнего уровня завершены' : 'Пока нет задач'}</h3><p>{tasks.hasNextPage ? 'Загрузите ещё задачи. Подзадачи находятся в карточках родителей.' : (inactive.length || ideas.length) ? 'Неактивные задачи и идеи доступны в отдельных списках ниже.' : completed.length ? 'Подзадачи доступны в карточках родителей.' : 'Добавьте первую задачу в строке выше.'}</p></div> : <TaskList key={`${projectId}-active`} views={active.slice(0, activeLimit)} startNumber={1} label="Открытые задачи" onBusyChange={setActiveListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onToggle={toggle} onOpen={openTask} onMove={moveTask} />}
          {(active.length > activeLimit || tasks.hasNextPage) && <button type="button" className={styles.secondary} disabled={tasks.isFetchingNextPage || Boolean(tasks.error)} onClick={() => showNext('active')}>{tasks.isFetchingNextPage ? 'Загружаем…' : 'Загрузить следующие открытые задачи'}</button>}
        </section>
        <Collapsible.Root open={inactiveOpen} onOpenChange={setInactiveOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={inactiveOpen ? '' : styles.chevronClosed} />Неактивные ({inactive.length})</Collapsible.Trigger>
          <Collapsible.Content>
            <p className={styles.agentHint}>Чтобы вернуть задачу в открытый список, выберите категорию «Активная» в её карточке.</p>
            {!completeProject ? <p role="status" className={styles.loading}>{tasks.error ? 'Не удалось загрузить все неактивные задачи. Обновите список.' : 'Загружаем неактивные задачи…'}</p> : <>
              <TaskList key={`${projectId}-inactive`} views={inactive.slice(0, inactiveLimit)} startNumber={active.length + 1} label="Неактивные задачи" onBusyChange={setInactiveListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onToggle={toggle} onOpen={openTask} onMove={moveTask} />
              {inactive.length === 0 && <p className={styles.completedEmpty}>Неактивные задачи появятся здесь.</p>}
              {inactive.length > inactiveLimit && <button type="button" className={styles.secondary} onClick={() => showNext('inactive')}>Загрузить следующие неактивные задачи</button>}
            </>}
          </Collapsible.Content>
        </Collapsible.Root>
        <Collapsible.Root open={ideaOpen} onOpenChange={setIdeaOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={ideaOpen ? '' : styles.chevronClosed} />Идеи ({ideas.length})</Collapsible.Trigger>
          <Collapsible.Content>
            <p className={styles.agentHint}>Чтобы взять идею в работу, выберите категорию «Активная» в её карточке.</p>
            {!completeProject ? <p role="status" className={styles.loading}>{tasks.error ? 'Не удалось загрузить все идеи. Обновите список.' : 'Загружаем идеи…'}</p> : <>
              <TaskList key={`${projectId}-ideas`} views={ideas.slice(0, ideaLimit)} startNumber={active.length + inactive.length + 1} label="Идеи" onBusyChange={setIdeaListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onToggle={toggle} onOpen={openTask} onMove={moveTask} />
              {ideas.length === 0 && <p className={styles.completedEmpty}>Идеи появятся здесь.</p>}
              {ideas.length > ideaLimit && <button type="button" className={styles.secondary} onClick={() => showNext('idea')}>Загрузить следующие идеи</button>}
            </>}
          </Collapsible.Content>
        </Collapsible.Root>
        <Collapsible.Root open={completedOpen} onOpenChange={setCompletedOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={completedOpen ? '' : styles.chevronClosed} />Завершённые ({completed.length})</Collapsible.Trigger>
          <Collapsible.Content>
            <p className={styles.agentHint}>Сначала недавно завершённые.</p>
            {!completeProject ? <p role="status" className={styles.loading}>{tasks.error ? 'Не удалось загрузить все завершённые задачи. Обновите список.' : 'Загружаем завершённые задачи…'}</p> : <>
              <TaskList key={`${projectId}-completed`} views={completed.slice(0, completedLimit)} startNumber={active.length + inactive.length + ideas.length + 1} label="Завершённые задачи" onBusyChange={setCompletedListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={null} onToggle={toggle} onOpen={openTask} onMove={moveTask} />
              {completed.length === 0 && <p className={styles.completedEmpty}>Завершённые задачи появятся здесь.</p>}
              {completed.length > completedLimit && <button type="button" className={styles.secondary} onClick={() => showNext('completed')}>Загрузить следующие завершённые задачи</button>}
            </>}
          </Collapsible.Content>
        </Collapsible.Root>
        {diagnostics.length > 0 && <details className={styles.warning}><summary>Проблемы файлов ({diagnostics.length})</summary><p>Доступные задачи показаны; файлы с ошибками не изменяются.</p><ul className={styles.diagnostics}>{diagnostics.map(item => <li key={`${item.path}:${item.code}:${item.message}`}><code>{item.path}</code><p>{item.message}</p></li>)}</ul></details>}
        <footer className={styles.projectFooter}><Folder size={14} /><span title={selected?.canonical_path}>{selected?.canonical_path}</span><span className={styles.shortcut}>Ctrl + N — новая задача</span></footer>
        </>}
      </>}
      </>}
    </main>
    <AgentSettingsDialog open={agentOpen} onOpenChange={setAgentOpen} projects={projects.data?.projects ?? []} />
    {databaseSession && <ApplicationSettingsDialog open={settingsOpen} onOpenChange={setSettingsOpen} database={databaseSession.database} onChanged={databaseSession.adopt} beforeSwitch={requestDatabaseChange} />}
    <DiscardDialog open={Boolean(databaseNavigation)} onStay={() => setDatabaseNavigation(null)} onDiscard={() => { const action = databaseNavigation?.action; setDatabaseNavigation(null); action?.(); }} />
    <ConnectProjectDialog open={connectOpen} onOpenChange={setConnectOpen} onConnected={connectedProject} />
  </div>;
}

function OpenTaskCard({ view, project, onNavigate, navigationRef, timezone, backLabel, blocked = false, onBusyChange }: { view: TaskView; project?: ProjectView; onNavigate: (view: TaskView | null) => void; navigationRef: Ref<TaskCardHandle>; timezone: string; backLabel?: string; blocked?: boolean; onBusyChange?: (busy: boolean) => void }) {
  const unavailable = !project || project.availability === 'unavailable';
  const tasks = useProjectTasks(view.task.project_id, !unavailable);
  const views = useMemo(() => tasks.data?.pages.flatMap(page => page.tasks) ?? [], [tasks.data]);
  return <TaskCard navigationRef={navigationRef} timezone={timezone} backLabel={backLabel} onBusyChange={onBusyChange} projectName={project?.name ?? 'Проект недоступен'} view={views.find(item => item.task.id === view.task.id) ?? view} views={views}
    canWrite={!blocked && project?.availability === 'available' && !project.project?.archived_at} projectUnavailable={unavailable}
    hasMore={Boolean(tasks.hasNextPage)} projectListComplete={Boolean(tasks.data) && !tasks.hasNextPage && !tasks.error} loadingMore={tasks.isFetchingNextPage} loadMore={() => void tasks.fetchNextPage()} onNavigate={onNavigate} />;
}

function ConnectProjectDialog({ open, onOpenChange, onConnected }: { open: boolean; onOpenChange: (open: boolean) => void; onConnected: (project: ProjectView) => void }) {
  const [path, setPath] = useState('');
  const [choosing, setChoosing] = useState(false);
  const [pickerError, setPickerError] = useState<ApiError | null>(null);
  const attempt = useRef<{ path: string; requestId: string } | null>(null);
  const connect = useMutation({ mutationFn: ({ path, requestId }: { path: string; requestId: string }) => connectProject(path, requestId), onSuccess: project => { onConnected(project); onOpenChange(false); setPath(''); attempt.current = null; } });
  const busy = connect.isPending || choosing;
  async function choose() {
    setChoosing(true); setPickerError(null);
    try { const chosen = await chooseProjectFolder(); if (chosen) { setPath(chosen); connect.reset(); } }
    catch (error) { setPickerError(normalizeError(error)); }
    finally { setChoosing(false); }
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    if (!path.trim() || busy) return;
    const chosen = path.trim();
    if (attempt.current?.path !== chosen) attempt.current = { path: chosen, requestId: crypto.randomUUID() };
    connect.mutate(attempt.current);
  }
  return <Dialog.Root open={open} onOpenChange={next => { if (!busy) { onOpenChange(next); connect.reset(); setPickerError(null); } }}>
    <Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog}>
      <Dialog.Title className={styles.dialogTitle}>Подключить проект</Dialog.Title>
      <Dialog.Description className={styles.dialogDescription}>Выберите существующую папку. Задачи сохраняются в открытой базе, в папке проекта остаётся небольшой файл с его ID.</Dialog.Description>
      <Dialog.Close asChild><button type="button" className={styles.closeButton} aria-label="Закрыть окно подключения" disabled={busy}><X size={18} /></button></Dialog.Close>
      <form onSubmit={submit}>
        <label htmlFor="project-path">Папка проекта</label>
        <div className={styles.pathField}><input id="project-path" placeholder="/home/user/projects/my-project" value={path} disabled={busy} onChange={event => { setPath(event.target.value); connect.reset(); }} /><button type="button" className={styles.secondary} disabled={busy} onClick={() => void choose()}>{choosing ? 'Выбираем…' : 'Выбрать папку…'}</button></div>
        {connect.error && <ErrorMessage error={connect.error} context="project" />}{pickerError && <ErrorMessage error={pickerError} context="project" />}
        <div className={styles.dialogActions}><Dialog.Close asChild><button type="button" className={styles.secondary} disabled={busy}>Отмена</button></Dialog.Close><button type="submit" className={styles.primary} disabled={!path.trim() || busy}>{connect.isPending ? 'Подключаем…' : 'Подключить'}</button></div>
      </form>
    </Dialog.Content></Dialog.Portal>
  </Dialog.Root>;
}
