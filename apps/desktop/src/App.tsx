import orbit from './OrbitNavigation.module.css';
import { useEffect, useEffectEvent, useMemo, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import type { FormEvent, Ref } from 'react';
import { QueryClient, QueryClientProvider, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import * as Collapsible from '@radix-ui/react-collapsible';
import * as Dialog from '@radix-ui/react-dialog';
import { CalendarDays, Check, ChevronDown, Folder, ListTodo, Plus, RefreshCw, Settings, Sun, X } from 'lucide-react';
import { bootstrap, chooseProjectFolder, claimProjectActivation, connectProject, createTask, desktopTrayAvailable, finishProjectActivation, isDesktop, listenProjectActivation, moveTaskToProject, normalizeError, openProjectFolder, openProjectTerminal, reorderTask, patchTask, listTasks, validateProjectActivation } from './bridge';
import { runProjectTerminalAction, syncRequest } from './bridge';
import { useProjectActions } from './ProjectActionSettings';
import type { ApiError, ProjectView, TaskView } from './bridge';
import type { ProjectsListResult, ReorderTask } from '../../../packages/contracts';
import rows from './TaskRows.module.css';
import styles from './App.module.css';
import { AgentSettingsDialog } from './AgentSettings';
import { AfishaBanner } from './AfishaBanner';
import { ProjectTree } from './ProjectTree';
import { TaskCard, type TaskCardHandle } from './TaskCard';
import { useProjectTasks } from './taskQueries';
import { useTaskPageSize } from './TaskDisplaySettings';
import { taskCategory } from './taskActivity';
import { completedNewestFirst, projectRootTasks, TaskList, type Placement } from './TaskList';
import { calendarDay, DashboardView, overviewNames, type Overview, type OverviewFilters } from './DashboardView';
import { ApplicationSettingsDialog, DatabaseWorkspace, type DatabaseSession } from './DatabaseSettings';
import { ProjectInstructions } from './ProjectInstructions';
import { ProjectDropButton } from './ProjectDropButton';
import { TaskDragProvider, TaskDropZone, type TaskCategory } from './TaskDrag';
import { Tooltip } from './Tooltip';
import { futureRecurrence, recurrenceOccurrence, recurrenceRule, useCalendarClock } from './recurrence';
import { formatDate } from './plannedDates';
import { TaskBadges } from './userTask';
import { nextTaskTitle } from './cardDraft';
import { SyncExitGuard } from './SyncExitGuard';

export function createQueryClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false, refetchOnWindowFocus: true }, mutations: { retry: false } } });
}
const client = createQueryClient();
export function App() { return <QueryClientProvider client={client}><DatabaseWorkspace>{session => <Tracker key={session.database.context} databaseSession={session} />}</DatabaseWorkspace></QueryClientProvider>; }

function ErrorMessage({ error, retry, retryLabel = 'Обновить задачи', context = 'task' }: { error: unknown; retry?: () => void; retryLabel?: string; context?: 'task' | 'project' | 'order' }) {
  const detail = normalizeError(error);
  return <div className={styles.error} role="alert">
    <strong>{detail.code === 'CONFLICT' ? context === 'project' ? 'Конфликт подключения пространства' : context === 'order' ? 'Порядок задач уже изменился' : 'Задача уже изменилась' : 'Не удалось выполнить действие'}</strong>
    <p>{detail.message}</p>
    {detail.code === 'CONFLICT' && <p>{context === 'project' ? 'Проверьте выбранную папку и путь уже подключённого пространства.' : 'Обновите список и повторите действие с актуальной версией. Ваши изменения не были записаны поверх другой версии.'}</p>}
    {Object.entries(detail.field_errors).map(([field, message]) => <p key={field}>{message}</p>)}
    {retry && <button tabIndex={-1} type="button" className={styles.textButton} onClick={retry}>{retryLabel}</button>}
  </div>;
}

export function Tracker({ databaseSession }: { databaseSession?: DatabaseSession } = {}) {
  const queryClient = useQueryClient();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [overview, setOverview] = useState<Overview | null>('today');
  const [overviewFilters, setOverviewFilters] = useState<OverviewFilters>({ done: false, canceled: false, archived: false });
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const [notice, setNotice] = useState('');
  const [manualRefreshing, setManualRefreshing] = useState(false);
  const [initialEditTitle, setInitialEditTitle] = useState(false);
  const [completionToast, setCompletionToast] = useState(false);
  const toastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (toastTimer.current) clearTimeout(toastTimer.current); }, []);
  const now = useCalendarClock();
  const dateParts = overview === 'today' ? new Intl.DateTimeFormat('ru-RU', { weekday: 'long', month: 'long', day: 'numeric', timeZone: timezone }).formatToParts(now) : [];
  const [futureOpen, setFutureOpen] = useState(false);
  const [activeOpen, setActiveOpen] = useState(true);
  const [completedOpen, setCompletedOpen] = useState(false);
  const [inactiveOpen, setInactiveOpen] = useState(false);
  const [ideaOpen, setIdeaOpen] = useState(false);
  const activeSize = useTaskPageSize('active'), inactiveSize = useTaskPageSize('inactive'), ideaSize = useTaskPageSize('idea'), completedSize = useTaskPageSize('completed');
  const [visiblePages, setVisiblePages] = useState({ key: '', active: 1, inactive: 1, idea: 1, completed: 1 });
  const [connectOpen, setConnectOpen] = useState(false);
  const [agentOpen, setAgentOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [openConflicts, setOpenConflicts] = useState(false);
  const syncConflicts = useQuery({
    queryKey: ['sync-conflicts', databaseSession?.database.context],
    queryFn: () => syncRequest<{ pending: boolean }>('conflicts.summary'),
    enabled: isDesktop && Boolean(databaseSession) && !settingsOpen,
    refetchInterval: 10000,
  });
  const [projectInstructionsOpen, setProjectInstructionsOpen] = useState(false);
  const [cardBusy, setCardBusy] = useState(false);
  const [movePending, setMovePending] = useState(false);
  const [moveError, setMoveError] = useState<ApiError | null>(null);
  const [activeListBusy, setActiveListBusy] = useState(false);
  const [inactiveListBusy, setInactiveListBusy] = useState(false);
  const [ideaListBusy, setIdeaListBusy] = useState(false);
  const [completedListBusy, setCompletedListBusy] = useState(false);
  const [projectActionError, setProjectActionError] = useState<unknown>(null);
  const [openedTask, setOpenedTask] = useState<TaskView | null>(null);
  const [activation, setActivation] = useState<{ id: string; projectId: string; database: string; expires: number } | null>(null);
  const [validatingActivation, setValidatingActivation] = useState(false);
  const projectScroll = useRef(new Map<string, number>());
  const returnTaskId = useRef<string | null>(null);
  const cardNavigation = useRef<TaskCardHandle>(null);
  const createButtonRef = useRef<HTMLButtonElement>(null);
  const settingsButtonRef = useRef<HTMLButtonElement>(null);
  const createAttempts = useRef(new Map<string, { title: string; requestId: string }>());
  const updateAttempts = useRef(new Map<string, string>());
  const reorderAttempts = useRef(new Map<string, string>());
  const dropAttempts = useRef(new Map<string, string>());
  const moveAttempts = useRef(new Map<string, string>());
  const moveInFlight = useRef(false);
  const projects = useQuery({ queryKey: ['projects'], queryFn: bootstrap, enabled: isDesktop, refetchInterval: 2000, refetchIntervalInBackground: false });
  const visibleProjects = useMemo(() => projects.data?.projects.filter(project => project.availability !== 'unavailable') ?? [], [projects.data]);
  const moveTargets = visibleProjects.filter(project => project.availability === 'available' && !project.project?.archived_at);
  const alternateCreationTargets = overview ? moveTargets.filter(project => project.project_id !== projects.data?.personal_project_id) : [];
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
  const tasksKey = ['tasks', projectId];
  const tasks = useProjectTasks(projectId, !overview);
  const views = useMemo(() => tasks.data?.pages.flatMap(page => page.tasks) ?? [], [tasks.data]);
  const roots = projectRootTasks(views, Boolean(tasks.data) && !tasks.hasNextPage && !tasks.error);
  const active = roots.filter(view => taskCategory(view.task) === 'active' && !futureRecurrence(view.task, now));
  const future = views.filter(view => !view.task.deleted_at && taskCategory(view.task) === 'active' && futureRecurrence(view.task, now));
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
    if (!overview && !openedTask && tasks.hasNextPage && !tasks.isFetching && !tasks.error && (completedOpen || inactiveOpen || ideaOpen || futureOpen || active.length <= activeLimit)) void tasks.fetchNextPage();
  }, [overview, openedTask, completedOpen, inactiveOpen, ideaOpen, futureOpen, active.length, activeLimit, tasks.hasNextPage, tasks.isFetching, tasks.error, tasks.fetchNextPage]);
  function showNext(section: 'active' | 'inactive' | 'idea' | 'completed') {
    setVisiblePages({ ...pages, [section]: pages[section] + 1 });
  }
  const canWrite = creationProject?.availability === 'available' && !creationProject.project?.archived_at;
  const pageOrderEtag = tasks.data?.pages[0]?.order_etag ?? null;
  const orderEtag = !tasks.error && tasks.data?.pages.every(page => page.order_etag === pageOrderEtag) ? pageOrderEtag : null;
  const diagnostics = [...new Map([...(selected?.diagnostics ?? []), ...(tasks.data?.pages.flatMap(page => page.diagnostics) ?? [])].map(item => [`${item.path}:${item.code}:${item.message}`, item])).values()];

  async function refresh() {
    if (manualRefreshing) return;
    setManualRefreshing(true);
    setNotice('');
    setMoveError(null);
    try {
      await projects.refetch();
      await queryClient.resetQueries({ queryKey: tasksKey, exact: true });
      await queryClient.resetQueries({ queryKey: ['dashboard'] });
    } finally { setManualRefreshing(false); }
  }
  const create = useMutation({
    mutationFn: async ({ projectId: target, title }: { projectId: string; title?: string }) => {
      let attempt = createAttempts.current.get(target);
      if (!attempt) {
        const targetTasks: TaskView[] = [];
        if (title === undefined) {
          const cursors = new Set<string>();
          let cursor: string | undefined;
          do {
            const page = await listTasks(target, cursor);
            targetTasks.push(...page.tasks);
            cursor = page.next_cursor ?? undefined;
            if (cursor && cursors.has(cursor)) throw new Error('Список задач не загрузился. Повторите создание.');
            if (cursor) cursors.add(cursor);
          } while (cursor);
        }
        attempt = { title: title ?? nextTaskTitle(targetTasks), requestId: crypto.randomUUID() };
        createAttempts.current.set(target, attempt);
      }
      return createTask(target, attempt.title, attempt.requestId);
    },
    onSuccess: async (saved, attempt) => {
      createAttempts.current.delete(attempt.projectId);
      openTask(saved, true);
      setNotice(saved.index_pending ? 'Задача сохранена. Список обновляется.' : 'Задача добавлена.');
      await queryClient.resetQueries({ queryKey: ['tasks', attempt.projectId], exact: true });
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
      requestAnimationFrame(() => document.getElementById(`task-open-${attempt.task_id}`)?.focus({ preventScroll: true }));
    },
  });
  const changeCategory = useMutation({
    mutationFn: async ({ view, category, target, placement }: { view: TaskView; category: TaskCategory; target?: TaskView; placement?: Placement }) => {
      const extensions = { ...view.task.extensions };
      if (category !== 'completed') {
        extensions['pts.inactive'] = category === 'inactive';
        extensions['pts.idea'] = category === 'idea';
        if (Object.hasOwn(extensions, 'ltt.inactive')) extensions['ltt.inactive'] = category === 'inactive';
      }
      const patch = category === 'completed' ? { status: 'done' as const } : {
        status: (taskCategory(view.task) === 'completed' ? 'todo' : view.task.status), extensions,
      };
      const key = JSON.stringify([view.task.project_id, view.task.id, view.etag, patch]);
      const requestId = updateAttempts.current.get(key) ?? crypto.randomUUID();
      updateAttempts.current.set(key, requestId);
      await patchTask(view, patch, requestId);
      updateAttempts.current.delete(key);
      // Category and position are separate existing operations. Re-read the
      // order version after the category write; a failed move keeps that write.
      if (target && placement && category !== 'completed') {
        try {
          const fresh = await listTasks(view.task.project_id);
          if (!fresh.order_etag) throw { code: 'IO_ERROR', message: 'Версия порядка недоступна.', retryable: true, field_errors: {} };
          await reorderTask({ project_id: view.task.project_id, task_id: view.task.id, target_task_id: target.task.id, placement, expected_order_etag: fresh.order_etag, request_id: crypto.randomUUID() });
        } catch (error) {
          const detail = normalizeError(error);
          throw { ...detail, message: `Категория изменена, но сохранить порядок не удалось. ${detail.message}` };
        }
      }
    },
    onSettled: async (_saved, _error, attempt) => {
      await queryClient.resetQueries({ queryKey: ['tasks', attempt.view.task.project_id], exact: true });
      await queryClient.invalidateQueries({ queryKey: ['dashboard'] });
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
  const openTerminal = useMutation({ mutationFn: openProjectTerminal });
  const projectActions = useProjectActions();
  const runTerminalAction = useMutation({ mutationFn: ({ projectId, actionId }: { projectId: string; actionId: string }) => {
    const action = projectActions.find(item => item.id === actionId);
    if (!action) throw new Error('Действие больше недоступно.');
    return runProjectTerminalAction(projectId, action.command, action.keepOpen);
  } });
  const tray = useQuery({ queryKey: ['desktop-tray'], queryFn: desktopTrayAvailable, enabled: isDesktop, staleTime: Infinity });
  const operationsPending = create.isPending || changeOrder.isPending || changeCategory.isPending || activeListBusy || inactiveListBusy || ideaListBusy || completedListBusy || dropConnect.isPending || movePending;
  const databaseBlocked = Boolean(databaseSession?.observed || databaseSession?.error);
  const navigationDisabled = operationsPending || databaseBlocked;
  const writing = navigationDisabled || cardBusy;
  function moveTask(view: TaskView, target: TaskView, placement: Placement, expectedOrderEtag: string) {
    if (writing || !canWrite || !orderEtag || recurrenceOccurrence(view.task) || recurrenceOccurrence(target.task) || view.task.project_id !== projectId || target.task.project_id !== projectId || view.task.id === target.task.id || taskCategory(view.task) === 'completed' || taskCategory(view.task) !== taskCategory(target.task)) return;
    const request = { project_id: projectId, task_id: view.task.id, target_task_id: target.task.id, placement, expected_order_etag: expectedOrderEtag };
    const key = JSON.stringify(request);
    const requestId = reorderAttempts.current.get(key) ?? crypto.randomUUID();
    reorderAttempts.current.set(key, requestId);
    setNotice(''); create.reset();
    changeOrder.mutate({ ...request, request_id: requestId });
  }

  function dropTask(source: { view: TaskView; orderEtag: string }, category: TaskCategory, target?: TaskView, placement?: Placement) {
    const { view } = source;
    if (writing || !canWrite || !orderEtag || view.availability !== 'available' || view.task.deleted_at || recurrenceOccurrence(view.task) || view.task.project_id !== projectId || (target && (target.task.project_id !== projectId || recurrenceOccurrence(target.task)))) return;
    if (taskCategory(view.task) === category) {
      if (category !== 'completed' && target && placement) moveTask(view, target, placement, source.orderEtag);
      return;
    }
    if (category === 'completed' && futureRecurrence(view.task, new Date())) return;
    if (category === 'completed' && !recurrenceRule(view.task) && !(view.task.outcome ?? '').trim()) {
      if (toastTimer.current) clearTimeout(toastTimer.current);
      setCompletionToast(true);
      toastTimer.current = setTimeout(() => setCompletionToast(false), 1000);
      return;
    }
    changeCategory.reset(); changeOrder.reset(); setNotice('');
    changeCategory.mutate({ view, category, target, placement });
  }
  function openTask(view: TaskView, editTitle = false) {
    projectScroll.current.set(listContext, window.scrollY);
    returnTaskId.current = view.task.id;
    setInitialEditTitle(editTitle);
    setOpenedTask(view);
    setMoveError(null);
  }
  function transferTask(view: TaskView, targetProjectId: string) {
    const navigation = cardNavigation.current;
    if (operationsPending || databaseBlocked || (cardBusy && !navigation) || moveInFlight.current || validatingActivation || view.task.project_id === targetProjectId
      || !moveTargets.some(project => project.project_id === targetProjectId)) return;
    if (!navigation && (view.availability !== 'available' || view.task.deleted_at || recurrenceOccurrence(view.task))) return;
    if (openedTask && (openedTask.task.id !== view.task.id || openedTask.task.project_id !== view.task.project_id)) return;
    const focused = document.activeElement;
    moveInFlight.current = true;
    flushSync(() => { setMovePending(true); setMoveError(null); });
    const finish = (restoreFocus: boolean) => {
      moveInFlight.current = false;
      setMovePending(false);
      if (restoreFocus && focused instanceof HTMLElement) requestAnimationFrame(() => focused.focus({ preventScroll: true }));
    };
    async function move(saved: TaskView) {
      const sourceId = saved.task.project_id;
      const key = JSON.stringify([sourceId, saved.task.id, targetProjectId, saved.etag]);
      const requestId = moveAttempts.current.get(key) ?? crypto.randomUUID();
      moveAttempts.current.set(key, requestId);
      try {
        const moved = await moveTaskToProject(saved, targetProjectId, requestId);
        moveAttempts.current.delete(key);
        queryClient.setQueryData(['task', moved.task.project_id, moved.task.id], moved);
        for (const id of [sourceId, moved.task.project_id]) {
          void queryClient.invalidateQueries({ queryKey: ['tasks', id], exact: true });
        }
        void queryClient.invalidateQueries({ queryKey: ['dashboard'] });
        setSelectedId(moved.task.project_id);
        setOverview(null);
        setNotice('');
        openTask(moved);
        finish(false);
      } catch (reason) {
        setMoveError(normalizeError(reason));
        finish(true);
      }
    }
    if (navigation) navigation.requestLeave(saved => { void move(saved); }, () => finish(true));
    else void move(view);
  }
  function restoreProjectList(id: string, restoreTaskFocus = true) {
    requestAnimationFrame(() => {
      const taskButton = restoreTaskFocus && returnTaskId.current ? document.getElementById(`task-open-${returnTaskId.current}`) : null;
      (taskButton ?? createButtonRef.current)?.focus({ preventScroll: true });
      window.scrollTo({ top: projectScroll.current.get(id) ?? 0 });
    });
  }
  function requestPageChange(action: () => void, rejected?: () => void) {
    if (moveInFlight.current) { rejected?.(); return; }
    if (cardNavigation.current) cardNavigation.current.requestLeave(action, rejected); else action();
  }
  function droppedProject(path: string) {
    if (navigationDisabled || projects.isPending) return;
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
    requestPageChange(action);
  }

  function showProject(id: string) {
    setOpenedTask(null);
    setSelectedId(id);
    setOverview(null);
    setNotice('');
    setMoveError(null);
    create.reset();
    changeOrder.reset();
    setCompletedOpen(false);
    setFutureOpen(false);
    setInactiveOpen(false);
  }
  function selectProject(id: string) { requestPageChange(() => showProject(id)); }
  const database = databaseSession?.database.context;
  const canActivateProject = useEffectEvent(() => !navigationDisabled && !moveInFlight.current && !settingsOpen && !projectInstructionsOpen && !agentOpen && !connectOpen);
  const acceptActivation = useEffectEvent(async (context: string, active: () => boolean) => {
    const request = await claimProjectActivation(context);
    if (!request) return;
    const { id, project_id: projectId, expires_in_ms: remaining } = request;
    const expires = performance.now() + remaining;
    const reject = () => { void finishProjectActivation(context, id, false).catch(() => {}); };
    const eligible = () => active() && performance.now() < expires && canActivateProject();
    try {
      if (!eligible()) return reject();
      const listing = await queryClient.fetchQuery({ queryKey: ['projects'], queryFn: bootstrap });
      if (!eligible() || !listing.projects.some(project => project.project_id === projectId && project.availability !== 'unavailable')) return reject();
      requestPageChange(() => {
        void (async () => {
          if (!eligible()) return reject();
          flushSync(() => setValidatingActivation(true));
          try {
            if (!await validateProjectActivation(context, id) || !eligible()) return reject();
            showProject(projectId);
            setActivation({ id, projectId, database: context, expires });
          } finally {
            if (active()) setValidatingActivation(false);
          }
        })().catch(reject);
      }, reject);
    } catch { reject(); }
  });
  useEffect(() => {
    if (!isDesktop || !database || !projects.isSuccess) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    const take = () => { if (active) void acceptActivation(database, () => active).catch(() => {}); };
    void listenProjectActivation(take).then(stop => {
      if (!active) return stop();
      unlisten = stop;
      take();
    }).catch(take);
    return () => { active = false; unlisten?.(); };
  }, [database, projects.isSuccess]);
  useEffect(() => {
    if (!activation) return;
    const opened = database === activation.database && !databaseBlocked && !openedTask
      && overview === null && selected?.project_id === activation.projectId && performance.now() < activation.expires;
    setActivation(null);
    void finishProjectActivation(activation.database, activation.id, opened).catch(() => {});
  }, [activation, database, databaseBlocked, openedTask, overview, selected?.project_id]);
  function selectOverview(next: Overview) {
    requestPageChange(() => { setOpenedTask(null); setOverview(next); setNotice(''); setMoveError(null); create.reset(); changeOrder.reset(); });
  }
  function createNewTask(target = projectId) {
    if (operationsPending || databaseBlocked || !moveTargets.some(project => project.project_id === target)) return;
    setNotice('');
    create.mutate({ projectId: target, title: target === projectId ? nextTaskTitle(views) : undefined });
  }
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (validatingActivation) return;
      if (event.ctrlKey && event.key.toLowerCase() === 'n' && !document.querySelector('[role="dialog"], [role="alertdialog"]')) {
        event.preventDefault();
        requestPageChange(() => createNewTask());
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  if (!isDesktop) return <main className={styles.browserWarning}><h1>Откройте настольное приложение</h1><p>Задачи доступны в окне Tauri. Запустите приложение через <code>npm run tauri:dev</code>.</p></main>;

  return <SyncExitGuard requestLeave={requestPageChange} pendingWrites={operationsPending} trayAvailable={tray.data === true}>
    <svg className={styles.afishaFilter} width="0" height="0" focusable="false" aria-hidden="true">
      <filter id="pts-afisha-ink-edge" colorInterpolationFilters="sRGB">
        <feTurbulence type="fractalNoise" baseFrequency=".48" numOctaves="2" seed="12" result="edgeNoise" />
        <feDisplacementMap in="SourceGraphic" in2="edgeNoise" scale="2.3" xChannelSelector="R" yChannelSelector="G" />
      </filter>
    </svg>
    {movePending && <p className={styles.moveProjectStatus} role="status">Переносим задачу…</p>}
    <TaskDragProvider disabled={writing || !canWrite} onDrop={dropTask} onProjectDrop={transferTask}><div className={styles.app} inert={validatingActivation || movePending}>
    <aside className={`${styles.sidebar} ${orbit.rail}`} aria-label="Пространства">
      <div className={styles.brand}><span className={`${styles.brandMark} ${orbit.brandIcon}`} aria-hidden="true"><Check size={20} />
        <svg className={orbit.mark} width="34" height="34" viewBox="0 0 34 34" fill="none">
          <circle cx="17" cy="17" r="8" fill="currentColor" />
          <ellipse cx="17" cy="17" rx="16" ry="5.6" transform="rotate(-35 17 17)" stroke="currentColor" strokeWidth="1.6" />
        </svg></span><span>Personal Tracking System</span></div>
      <nav className={styles.overviewNav} aria-label="Общие представления">
        {([['today', Sun], ['upcoming', CalendarDays], ['all', ListTodo]] as const).map(([view, Icon]) => <button tabIndex={-1} key={view} type="button" className={`${styles.projectButton} ${!openedTask && overview === view ? styles.selected : ''}`} aria-current={!openedTask && overview === view ? 'page' : undefined} disabled={navigationDisabled} onClick={() => selectOverview(view)}><Icon size={18} /><span>{overviewNames[view]}</span></button>)}
      </nav>
      <div className={`${styles.navHeader} ${orbit.spacesHeading}`}><span>Мои пространства</span><span className={styles.count}>{visibleProjects.length}</span></div>
      <ProjectDropButton disabled={navigationDisabled || projects.isPending} onClick={() => requestPageChange(() => { setOpenedTask(null); setConnectOpen(true); })} onDrop={droppedProject} onError={setProjectActionError} />
      <nav className={`${styles.projectList} ${orbit.spaces}`} aria-label="Список пространств">
        <ProjectTree projects={visibleProjects} personalId={projects.data?.personal_project_id} selectedId={openedTask?.task.project_id ?? (overview ? '' : projectId)} disabled={navigationDisabled}
          onSelect={selectProject} onOpenFolder={id => { setProjectActionError(null); requestPageChange(() => openFolder.mutate(id)); }}
          onOpenTerminal={id => { setProjectActionError(null); requestPageChange(() => openTerminal.mutate(id)); }}
          terminalActions={isDesktop ? projectActions : []}
          onRunTerminalAction={(projectId, actionId) => { setProjectActionError(null); requestPageChange(() => runTerminalAction.mutate({ projectId, actionId })); }} />
      </nav>
      <button tabIndex={-1} type="button" className={`${styles.connectButton} ${orbit.setting} ${orbit.firstSetting}`} disabled={writing} onClick={() => setAgentOpen(true)}><Settings size={17} />Настройки агента</button>
      {databaseSession && <button tabIndex={-1} type="button" ref={settingsButtonRef} className={`${styles.connectButton} ${orbit.setting}`} disabled={operationsPending} onClick={() => setSettingsOpen(true)}><Settings size={17} />Настройки приложения</button>}
      <div className={`${styles.sidebarFooter} ${orbit.railFooter}`}><span className={styles.localDot} />На вашем устройстве</div>
    </aside>
    <main className={styles.main}>
      {moveError && <ErrorMessage error={moveError} />}
      {Boolean(projectActionError) && <ErrorMessage error={projectActionError} context="project" />}
      {openFolder.error && <ErrorMessage error={openFolder.error} context="project" />}
      {openTerminal.error && <ErrorMessage error={openTerminal.error} context="project" />}
      {runTerminalAction.error && <ErrorMessage error={runTerminalAction.error} context="project" />}
      {dropConnect.error && <ErrorMessage error={dropConnect.error} context="project" />}
      {dropConnect.isPending && <p role="status" className={styles.notice}>Подключаем пространство…</p>}
      {databaseBlocked && <div role="alert" className={styles.warning}>
        <strong>{databaseSession?.observed ? 'В другом окне выбрана другая база' : 'Выбранная база недоступна'}</strong>
        <p>Ваш открытый текст сохранён в окне. Запись приостановлена, чтобы изменения не попали в другую базу.</p>
        {databaseSession?.observed ? <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => requestDatabaseChange(() => { if (databaseSession.observed) void databaseSession.adopt(databaseSession.observed); })}>Открыть выбранную базу в этом окне</button> : <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => setSettingsOpen(true)}>Выбрать базу…</button>}
      </div>}
      <AfishaBanner key={openedTask ? `task:${openedTask.task.project_id}:${openedTask.task.id}` : overview ?? `project:${projectId}`} />
      {openedTask ? <OpenTaskCard key={`${openedTask.task.project_id}:${openedTask.task.id}`} view={openedTask} initialEditTitle={initialEditTitle}
        project={projects.data?.projects.find(project => project.project_id === openedTask.task.project_id)} navigationRef={cardNavigation} timezone={timezone} blocked={databaseBlocked} onBusyChange={setCardBusy} backLabel={overview ? `Назад: ${overviewNames[overview]}` : undefined}
        moveTargets={moveTargets.filter(project => project.project_id !== openedTask.task.project_id)} movePending={movePending} onMoveProject={id => transferTask(openedTask, id)}
        onNavigate={(next, editTitle = false) => {
          const originalVisible = visibleProjects.some(project => project.project_id === openedTask.task.project_id);
          if (!next && originalVisible && !overview) setSelectedId(openedTask.task.project_id);
          setInitialEditTitle(editTitle);
          setOpenedTask(next);
          setMoveError(null);
          if (!next) restoreProjectList(overview ? listContext : originalVisible ? openedTask.task.project_id : projectId, Boolean(overview) || originalVisible);
        }} /> : <>
      <header className={overview === 'today' ? `${styles.header} ${styles.todayHeader}` : styles.header} data-overview={overview ?? undefined}>
        <div className={styles.headerTitle}>
          {overview !== 'today' && <p className={styles.eyebrow}>{overview ? 'ОБЩИЙ ОБЗОР' : 'ПРОЕКТ'}</p>}
          <h1>{overview ? overviewNames[overview] : selected?.name ?? 'Ваши задачи'}</h1>
          {overview === 'today' && <time dateTime={calendarDay(now, timezone)} aria-label={dateParts.map(part => part.value).join('')}>{dateParts.map((part, index) => <span key={index} data-part={part.type}>{part.value}</span>)}</time>}
        </div>
        <button tabIndex={-1} id="refresh-tasks-button" type="button" className={styles.iconButton} aria-label="Обновить задачи" title="Обновить задачи" disabled={writing || manualRefreshing} onClick={() => { changeOrder.reset(); void refresh(); }}><RefreshCw size={18} className={manualRefreshing ? styles.spinning : ''} /></button>
        <div className={styles.createTaskActions}>
        {creationProject && creationProject.availability !== 'unavailable' && <Tooltip content={overview ? 'Создать задачу в «Личное» · Ctrl + N' : 'Создать задачу · Ctrl + N'}><button tabIndex={-1} id="create-task-button" ref={createButtonRef} type="button" className={styles.primary} disabled={writing || !canWrite} onClick={() => createNewTask()}><Plus size={20} aria-hidden="true" />{create.isPending ? 'Создаём…' : overview ? 'Добавить в Личное' : 'Добавить задачу'}</button></Tooltip>}
        {alternateCreationTargets.length > 0 && <CreateInSpace projects={alternateCreationTargets} disabled={writing || databaseBlocked} onCreate={createNewTask} />}
        </div>
      </header>
      {!overview && selected && selected.project_id !== projects.data?.personal_project_id && <ProjectInstructions key={selected.project_id} projectId={selected.project_id} projectName={selected.name} disabled={writing} onOpenChange={setProjectInstructionsOpen} />}
      {projects.isPending && <p role="status" className={styles.loading}>Открываем локальные пространства…</p>}
      {projects.error && <ErrorMessage error={projects.error} retry={() => void refresh()} />}
      {!projects.isPending && !selected && <div className={styles.empty}><h3>Нет доступных пространств</h3><p>Подключите папку или восстановите доступ к диску. Доступные пространства появятся автоматически.</p></div>}
      {(overview || selected) && <>
        {!overview && selected && selected.availability !== 'available' && <div className={styles.warning} role="status">{selected.availability === 'read_only' ? 'Папка пространства доступна только для чтения.' : 'Нет доступа к папке пространства. Проверьте подключение диска и обновите список.'}</div>}
        {create.error && <ErrorMessage error={create.error} retryLabel="Повторить создание" retry={create.variables && !writing && normalizeError(create.error).retryable ? () => createNewTask(create.variables?.projectId) : undefined} />}
        {changeCategory.error && <ErrorMessage error={changeCategory.error} retry={() => { changeCategory.reset(); void refresh(); }} />}
        {changeOrder.error && <>
          <ErrorMessage error={changeOrder.error} context="order" retry={() => { changeOrder.reset(); void refresh(); }} />
          {normalizeError(changeOrder.error).retryable && normalizeError(changeOrder.error).code !== 'CONFLICT' && changeOrder.variables?.project_id === projectId && <button tabIndex={-1} type="button" className={styles.secondary} disabled={writing || !canWrite} onClick={() => changeOrder.variables && changeOrder.mutate(changeOrder.variables)}>Повторить перемещение</button>}
        </>}
        {!overview && tasks.error && <ErrorMessage error={tasks.error} retry={() => void refresh()} />}
        <p className={styles.notice} id="operation-result" role="status" aria-live="polite">{notice}</p>
        {overview ? projects.data && <DashboardView view={overview} filters={overviewFilters} onFilters={setOverviewFilters} projects={projects.data?.projects ?? []} timezone={timezone} disabled={writing} onOpen={openTask} /> : <>
        <TaskDropZone category="active" disabled={writing || !canWrite}><Collapsible.Root open={activeOpen} onOpenChange={setActiveOpen}><section aria-labelledby="active-heading" className={styles.taskSection}>
          <h2 id="active-heading"><Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={activeOpen ? '' : styles.chevronClosed} />Нужно сделать ({active.length})</Collapsible.Trigger></h2><Collapsible.Content>
          {tasks.isPending ? <p role="status" className={styles.loading}>Загружаем задачи…</p> : active.length === 0 && !tasks.error ? <div className={styles.empty}><div className={styles.emptyIcon}><Check size={25} /></div><h3>{tasks.hasNextPage ? 'На загруженных страницах нет открытых задач верхнего уровня' : (inactive.length || ideas.length || future.length) ? 'Нет активных задач верхнего уровня' : completed.length ? 'Все задачи верхнего уровня завершены' : 'Пока нет задач'}</h3></div> : <TaskList key={`${projectId}-active`} views={active.slice(0, activeLimit)} startNumber={1} label="Открытые задачи" onBusyChange={setActiveListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onOpen={openTask} onMove={moveTask} />}
          {(active.length > activeLimit || tasks.hasNextPage) && <button tabIndex={-1} type="button" className={styles.secondary} disabled={tasks.isFetchingNextPage || Boolean(tasks.error)} onClick={() => showNext('active')}>{tasks.isFetchingNextPage ? 'Загружаем…' : 'Загрузить следующие открытые задачи'}</button>}
        </Collapsible.Content></section></Collapsible.Root></TaskDropZone>
        {(future.length > 0 || tasks.hasNextPage) && <Collapsible.Root open={futureOpen} onOpenChange={setFutureOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={futureOpen ? '' : styles.chevronClosed} />Предстоящие повторения ({future.length}{tasks.hasNextPage ? '+' : ''})</Collapsible.Trigger>
          <Collapsible.Content>
            <ul className={styles.tasks} aria-label="Предстоящие повторения">{future.map(item => <li key={item.task.id} className={`${styles.childRow} ${rows.row} ${rows.singleAction}`}>
              <button tabIndex={-1} id={`task-open-${item.task.id}`} type="button" className={`${styles.cardTaskLink} ${rows.title}`} disabled={writing} onClick={() => openTask(item)}><TaskBadges task={item.task} /> {item.task.title}</button>
              {item.task.planned_on && <time className={styles.taskPlanned} dateTime={item.task.planned_on}>{formatDate(item.task.planned_on)}</time>}
            </li>)}</ul>
            {tasks.hasNextPage && !tasks.error && <p role="status" className={styles.loading}>Загружаем расписание…</p>}
          </Collapsible.Content>
        </Collapsible.Root>}
        <TaskDropZone category="inactive" disabled={writing || !canWrite}><Collapsible.Root open={inactiveOpen} onOpenChange={setInactiveOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={inactiveOpen ? '' : styles.chevronClosed} />Неактивные ({inactive.length})</Collapsible.Trigger>
          <Collapsible.Content>
            {!completeProject ? <p role="status" className={styles.loading}>{tasks.error ? 'Не удалось загрузить все неактивные задачи. Обновите список.' : 'Загружаем неактивные задачи…'}</p> : <>
              <TaskList key={`${projectId}-inactive`} views={inactive.slice(0, inactiveLimit)} startNumber={active.length + 1} label="Неактивные задачи" onBusyChange={setInactiveListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onOpen={openTask} onMove={moveTask} />
              {inactive.length === 0 && <p className={styles.completedEmpty}>Неактивные задачи появятся здесь.</p>}
              {inactive.length > inactiveLimit && <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => showNext('inactive')}>Загрузить следующие неактивные задачи</button>}
            </>}
          </Collapsible.Content>
        </Collapsible.Root></TaskDropZone>
        <TaskDropZone category="idea" disabled={writing || !canWrite}><Collapsible.Root open={ideaOpen} onOpenChange={setIdeaOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={ideaOpen ? '' : styles.chevronClosed} />Идеи ({ideas.length})</Collapsible.Trigger>
          <Collapsible.Content>
            {!completeProject ? <p role="status" className={styles.loading}>{tasks.error ? 'Не удалось загрузить все идеи. Обновите список.' : 'Загружаем идеи…'}</p> : <>
              <TaskList key={`${projectId}-ideas`} views={ideas.slice(0, ideaLimit)} startNumber={active.length + inactive.length + 1} label="Идеи" onBusyChange={setIdeaListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onOpen={openTask} onMove={moveTask} />
              {ideas.length === 0 && <p className={styles.completedEmpty}>Идеи появятся здесь.</p>}
              {ideas.length > ideaLimit && <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => showNext('idea')}>Загрузить следующие идеи</button>}
            </>}
          </Collapsible.Content>
        </Collapsible.Root></TaskDropZone>
        <TaskDropZone category="completed" disabled={writing || !canWrite}><Collapsible.Root open={completedOpen} onOpenChange={setCompletedOpen} className={styles.completed}>
          <Collapsible.Trigger className={styles.completedTrigger}><ChevronDown size={16} className={completedOpen ? '' : styles.chevronClosed} />Завершённые ({completed.length})</Collapsible.Trigger>
          <Collapsible.Content>
            {!completeProject ? <p role="status" className={styles.loading}>{tasks.error ? 'Не удалось загрузить все завершённые задачи. Обновите список.' : 'Загружаем завершённые задачи…'}</p> : <>
              <TaskList key={`${projectId}-completed`} views={completed.slice(0, completedLimit)} startNumber={active.length + inactive.length + ideas.length + 1} label="Завершённые задачи" onBusyChange={setCompletedListBusy} disabled={writing || !canWrite} openingDisabled={writing} orderEtag={orderEtag} onOpen={openTask} onMove={moveTask} />
              {completed.length === 0 && <p className={styles.completedEmpty}>Завершённые задачи появятся здесь.</p>}
              {completed.length > completedLimit && <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => showNext('completed')}>Загрузить следующие завершённые задачи</button>}
            </>}
          </Collapsible.Content>
        </Collapsible.Root></TaskDropZone>
        {diagnostics.length > 0 && <details className={styles.warning}><summary tabIndex={-1}>Проблемы файлов ({diagnostics.length})</summary><p>Доступные задачи показаны; файлы с ошибками не изменяются.</p><ul className={styles.diagnostics}>{diagnostics.map(item => <li key={`${item.path}:${item.code}:${item.message}`}><code>{item.path}</code><p>{item.message}</p></li>)}</ul></details>}
        <footer className={styles.projectFooter}><Folder size={14} /><span title={selected?.canonical_path}>{selected?.canonical_path}</span></footer>
        </>}
      </>}
      </>}
    </main>
    <AgentSettingsDialog open={agentOpen} onOpenChange={setAgentOpen} projects={projects.data?.projects ?? []} />
    {databaseSession && <ApplicationSettingsDialog open={settingsOpen} onOpenChange={open => { setSettingsOpen(open); if (!open) setOpenConflicts(false); }} openConflicts={openConflicts} database={databaseSession.database} onChanged={databaseSession.adopt} beforeSwitch={requestDatabaseChange} instructionsDisabled={databaseBlocked} triggerRef={settingsButtonRef} />}
    <ConnectProjectDialog open={connectOpen} onOpenChange={setConnectOpen} onConnected={connectedProject} />
    {syncConflicts.data?.pending && !settingsOpen && !completionToast && !agentOpen && !connectOpen && !projectInstructionsOpen &&
      <div role="status" className={styles.completionToast}>
        <p>Есть конфликты синхронизации.</p>
        <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => { setOpenConflicts(true); setSettingsOpen(true); }}>Устранить конфликты</button>
      </div>}
    {completionToast && <div role="status" className={styles.completionToast}>Для завершения задачи, заполните итог</div>}
  </div></TaskDragProvider></SyncExitGuard>;
}

function CreateInSpace({ projects, disabled, onCreate }: {
  projects: ProjectView[]; disabled: boolean; onCreate: (space: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const picker = useRef<HTMLDetailsElement>(null);
  const trigger = useRef<HTMLElement>(null);
  function closePicker() {
    setOpen(false);
    trigger.current?.focus();
  }
  useEffect(() => {
    if (!open) return;
    function closeOutside(event: PointerEvent) {
      if (!picker.current?.contains(event.target as Node)) setOpen(false);
    }
    document.addEventListener('pointerdown', closeOutside);
    return () => document.removeEventListener('pointerdown', closeOutside);
  }, [open]);
  return <details ref={picker} open={open} className={styles.createSpacePicker}
    onBlur={event => {
      if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setOpen(false);
    }}
    onKeyDown={event => {
      if (event.key === 'Escape' && open) { event.stopPropagation(); closePicker(); }
    }}>
    <summary tabIndex={-1} ref={trigger} className={styles.secondary} aria-disabled={disabled}
      onClick={event => { event.preventDefault(); if (!disabled) setOpen(!open); }}>В другое пространство…</summary>
    {open && <ul className={styles.createSpaceChoices} aria-label="Пространства для новой задачи">
      {projects.map(({ project_id, name, canonical_path }) => <li key={project_id}>
        <button tabIndex={-1} type="button" className={styles.textButton} disabled={disabled}
          onClick={() => { closePicker(); onCreate(project_id); }}>
          {name}
          {projects.some(project => project.project_id !== project_id && project.name === name)
            && <small>{canonical_path}</small>}
        </button>
      </li>)}
    </ul>}
  </details>;
}

function OpenTaskCard({ view, initialEditTitle, project, onNavigate, navigationRef, timezone, backLabel, blocked = false, onBusyChange, moveTargets, movePending, onMoveProject }: { view: TaskView; initialEditTitle?: boolean; project?: ProjectView; onNavigate: (view: TaskView | null, editTitle?: boolean) => void; navigationRef: Ref<TaskCardHandle>; timezone: string; backLabel?: string; blocked?: boolean; onBusyChange?: (busy: boolean) => void; moveTargets: ProjectView[]; movePending: boolean; onMoveProject: (id: string) => void }) {
  const unavailable = !project || project.availability === 'unavailable';
  const tasks = useProjectTasks(view.task.project_id, !unavailable);
  const views = useMemo(() => tasks.data?.pages.flatMap(page => page.tasks) ?? [], [tasks.data]);
  return <TaskCard initialEditTitle={initialEditTitle} navigationRef={navigationRef} timezone={timezone} backLabel={backLabel} onBusyChange={onBusyChange} projectName={project?.name ?? 'Пространство недоступно'} view={views.find(item => item.task.id === view.task.id) ?? view} views={views}
    canWrite={!blocked && project?.availability === 'available' && !project.project?.archived_at} projectUnavailable={unavailable}
    moveTargets={moveTargets} movePending={movePending} onMoveProject={onMoveProject}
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
      <Dialog.Title className={styles.dialogTitle}>Подключить пространство</Dialog.Title>
      <Dialog.Description className={styles.dialogDescription}>Выберите существующую папку. Задачи сохраняются в открытой базе, в выбранной папке остаётся небольшой файл с ID пространства.</Dialog.Description>
      <Dialog.Close asChild><button tabIndex={-1} type="button" className={styles.closeButton} aria-label="Закрыть окно подключения" disabled={busy}><X size={18} /></button></Dialog.Close>
      <form onSubmit={submit}>
        <label htmlFor="project-path">Папка пространства</label>
        <div className={styles.pathField}><input id="project-path" placeholder="/home/user/projects/my-project" value={path} disabled={busy} onChange={event => { setPath(event.target.value); connect.reset(); }} /><button tabIndex={-1} type="button" className={styles.secondary} disabled={busy} onClick={() => void choose()}>{choosing ? 'Выбираем…' : 'Выбрать папку…'}</button></div>
        {connect.error && <ErrorMessage error={connect.error} context="project" />}{pickerError && <ErrorMessage error={pickerError} context="project" />}
        <div className={styles.dialogActions}><Dialog.Close asChild><button tabIndex={-1} type="button" className={styles.secondary} disabled={busy}>Отмена</button></Dialog.Close><button tabIndex={-1} type="submit" className={styles.primary} disabled={!path.trim() || busy}>{connect.isPending ? 'Подключаем…' : 'Подключить'}</button></div>
      </form>
    </Dialog.Content></Dialog.Portal>
  </Dialog.Root>;
}
