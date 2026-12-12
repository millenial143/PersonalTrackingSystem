import { useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, Ref } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, Pencil, Trash2 } from 'lucide-react';
import type { TaskPatch } from '../../../packages/contracts';
import { createTask, getTask, normalizeError, patchTask } from './bridge';
import type { TaskView } from './bridge';
import { descendantIds } from './hierarchy';
import styles from './App.module.css';
import { requiresUser, UserTaskBadge } from './userTask';
import { projectTaskPositions } from './TaskList';
import { activityNames, taskActivity, taskCategory, type TaskActivity } from './taskActivity';
import { DeleteTaskDialog } from './DeleteTaskDialog';
import controls from './TaskControls.module.css';

export type TaskCardHandle = { requestLeave: (action: () => void) => void };

export function TaskCard({ view, views, canWrite, projectUnavailable = false, hasMore, projectListComplete = !hasMore, loadingMore, loadMore, onNavigate, navigationRef, projectName, timezone = Intl.DateTimeFormat().resolvedOptions().timeZone, backLabel = 'Назад к проекту', onBusyChange }: {
  view: TaskView; views: TaskView[]; canWrite: boolean; projectUnavailable?: boolean; hasMore: boolean; loadingMore: boolean;
  loadMore: () => void; onNavigate: (view: TaskView | null) => void; navigationRef: Ref<TaskCardHandle>; projectName: string;
  timezone?: string; backLabel?: string; onBusyChange?: (busy: boolean) => void; projectListComplete?: boolean;
}) {
  const queryClient = useQueryClient();
  const taskKey = ['task', view.task.project_id, view.task.id];
  const detail = useQuery({ queryKey: taskKey, queryFn: () => getTask(view.task.project_id, view.task.id), enabled: !projectUnavailable, refetchInterval: 2000, refetchIntervalInBackground: false });
  const current = detail.data ?? view;
  const [base, setBase] = useState(view);
  const [title, setTitle] = useState(view.task.title);
  const [description, setDescription] = useState(view.task.description);
  const [outcome, setOutcome] = useState(view.task.outcome ?? '');
  const [forUser, setForUser] = useState(requiresUser(view.task));
  const [activity, setActivity] = useState<TaskActivity>(taskActivity(view.task));
  const headingRef = useRef<HTMLHeadingElement>(null);
  const titleButtonRef = useRef<HTMLButtonElement>(null);
  const titleInputRef = useRef<HTMLTextAreaElement>(null);
  const descriptionRef = useRef<HTMLTextAreaElement>(null);
  const outcomeRef = useRef<HTMLTextAreaElement>(null);
  const [editingTitle, setEditingTitle] = useState(false);
  const restoreTitleFocus = useRef(false);
  useLayoutEffect(() => {
    function resizeEditors() {
      for (const editor of [titleInputRef.current, descriptionRef.current, outcomeRef.current]) {
        if (editor) { editor.style.height = 'auto'; editor.style.height = `${editor.scrollHeight}px`; }
      }
    }
    resizeEditors();
    window.addEventListener('resize', resizeEditors);
    return () => window.removeEventListener('resize', resizeEditors);
  }, [title, description, outcome, editingTitle]);
  useEffect(() => {
    if (editingTitle) {
      const editor = titleInputRef.current;
      editor?.focus();
      editor?.setSelectionRange(editor.value.length, editor.value.length);
    } else if (restoreTitleFocus.current) {
      restoreTitleFocus.current = false;
      titleButtonRef.current?.focus();
    }
  }, [editingTitle]);
  useEffect(() => { headingRef.current?.focus({ preventScroll: true }); window.scrollTo({ top: 0 }); }, []);
  const [parentId, setParentId] = useState(view.task.parent_task_id ?? '');
  const [date, setDate] = useState(view.task.due?.kind === 'date' ? view.task.due.date : '');
  const [plannedOn, setPlannedOn] = useState(view.task.planned_on ?? '');
  const [replaceDatetime, setReplaceDatetime] = useState(false);
  const [childTitle, setChildTitle] = useState('');
  const [pendingNavigation, setPendingNavigation] = useState<{ action: () => void } | null>(null);
  const afterSave = useRef<{ action: () => void } | null>(null);
  const attempts = useRef(new Map<string, string>());
  const childAttempts = useRef(new Map<string, string>());
  const [notice, setNotice] = useState('');
  const [deleting, setDeleting] = useState(false);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const preservedDatetime = base.task.due?.kind === 'datetime' && !replaceDatetime;
  const patch: TaskPatch = {};
  const forUserChanged = forUser !== requiresUser(base.task);
  const activityChanged = activity !== taskActivity(base.task);
  if (forUserChanged || activityChanged) {
    patch.extensions = { ...base.task.extensions };
    if (forUserChanged) { patch.extensions['pts.requires_user'] = forUser; if (Object.hasOwn(patch.extensions, 'ltt.requires_user')) patch.extensions['ltt.requires_user'] = forUser; }
    if (activityChanged) {
      patch.extensions['pts.idea'] = activity === 'idea';
      patch.extensions['pts.inactive'] = activity === 'inactive';
      if (Object.hasOwn(patch.extensions, 'ltt.inactive')) patch.extensions['ltt.inactive'] = activity === 'inactive';
    }
  }
  if (title.trim() !== base.task.title) patch.title = title.trim();
  if (description !== base.task.description) patch.description = description;
  if (outcome !== (base.task.outcome ?? '')) patch.outcome = outcome;
  if (parentId !== (base.task.parent_task_id ?? '')) patch.parent_task_id = parentId || null;
  if (plannedOn !== (base.task.planned_on ?? '')) patch.planned_on = plannedOn || null;
  if (!preservedDatetime) {
    const due = date ? { kind: 'date' as const, date } : null;
    if (JSON.stringify(due) !== JSON.stringify(base.task.due)) patch.due = due;
  }
  const dirty = Object.keys(patch).length > 0;
  const hasChildDraft = Boolean(childTitle.trim());
  const valid = title.trim().length > 0 && Array.from(title.trim()).length <= 300 && new TextEncoder().encode(description).length <= 65536 && new TextEncoder().encode(outcome).length <= 65536;
  const blockedParents = useMemo(() => descendantIds(views, view.task.id), [views, view.task.id]);
  const possibleParents = views.filter(item => !blockedParents.has(item.task.id));
  const children = views.filter(item => item.task.parent_task_id === view.task.id);
  const positions = useMemo(() => projectTaskPositions(views, projectListComplete), [views, projectListComplete]);
  const position = positions.get(view.task.id);
  const parent = views.find(item => item.task.id === current.task.parent_task_id);
  const dueDay = preservedDatetime && base.task.due?.kind === 'datetime'
    ? new Intl.DateTimeFormat('sv-SE', { timeZone: timezone, calendar: 'gregory', year: 'numeric', month: '2-digit', day: '2-digit' }).format(new Date(base.task.due.at))
    : date;
  const plannedAfterDue = Boolean(plannedOn && dueDay && plannedOn > dueDay);

  function accept(saved: TaskView) {
    setForUser(requiresUser(saved.task));
    setActivity(taskActivity(saved.task));
    setBase(saved); setTitle(saved.task.title); setDescription(saved.task.description);
    setOutcome(saved.task.outcome ?? '');
    setParentId(saved.task.parent_task_id ?? '');
    setPlannedOn(saved.task.planned_on ?? '');
    setDate(saved.task.due?.kind === 'date' ? saved.task.due.date : ''); setReplaceDatetime(false);
  }
  const save = useMutation({
    mutationFn: ({ snapshot, changes, requestId }: { snapshot: TaskView; changes: TaskPatch; requestId: string }) => patchTask(snapshot, changes, requestId),
    onSuccess: async saved => {
      await queryClient.cancelQueries({ queryKey: taskKey, exact: true });
      queryClient.setQueryData(taskKey, saved);
      accept(saved); setNotice('Изменения сохранены.');
      await queryClient.resetQueries({ queryKey: ['tasks', saved.task.project_id], exact: true });
      await queryClient.invalidateQueries({ queryKey: ['dashboard'] });
      const next = afterSave.current; afterSave.current = null;
      if (next) next.action();
    },
    onError: () => { afterSave.current = null; },
  });
  const createChild = useMutation({
    mutationFn: ({ title: newTitle, requestId }: { title: string; requestId: string }) => createTask(view.task.project_id, newTitle, requestId, { parent_task_id: view.task.id }),
    onSuccess: async (_, attempt) => {
      childAttempts.current.delete(attempt.title); setChildTitle(''); setNotice('Подзадача добавлена.');
      await queryClient.resetQueries({ queryKey: ['tasks', view.task.project_id], exact: true });
      await queryClient.invalidateQueries({ queryKey: ['dashboard'] });
    },
  });
  const busy = save.isPending || createChild.isPending || deleteBusy;
  useEffect(() => { onBusyChange?.(busy); return () => onBusyChange?.(false); }, [busy, onBusyChange]);
  const writable = canWrite && current.availability === 'available' && !current.task.deleted_at && !detail.error;
  const changedExternally = current.etag !== base.etag;
  useEffect(() => {
    if (!dirty && !hasChildDraft && !busy && detail.data && detail.data.etag !== base.etag) accept(detail.data);
  }, [dirty, hasChildDraft, busy, detail.data, base.etag]);
  function submitSave(event?: FormEvent) {
    event?.preventDefault();
    if (!dirty || !valid || busy || !writable || hasChildDraft) return;
    const key = JSON.stringify([base.etag, patch]);
    const requestId = attempts.current.get(key) ?? crypto.randomUUID();
    attempts.current.set(key, requestId);
    afterSave.current ??= { action: () => onNavigate(null) };
    setNotice(''); save.mutate({ snapshot: base, changes: patch, requestId });
  }
  function changeCompletion() {
    const reopen = base.task.status === 'done';
    if (!valid || busy || !writable || hasChildDraft || (!reopen && !outcome.trim())) return;
    const changes: TaskPatch = { ...patch, status: reopen ? 'todo' : 'done' };
    const key = JSON.stringify([base.etag, changes]);
    const requestId = attempts.current.get(key) ?? crypto.randomUUID();
    attempts.current.set(key, requestId);
    afterSave.current = reopen ? null : { action: () => onNavigate(null) };
    setNotice(''); save.mutate({ snapshot: base, changes, requestId });
  }
  function requestLeave(action: () => void) {
    if (busy) return;
    if (dirty || hasChildDraft) setPendingNavigation({ action }); else action();
  }
  useImperativeHandle(navigationRef, () => ({ requestLeave }));
  function navigate(target: TaskView | null) { requestLeave(() => onNavigate(target)); }
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented && !document.querySelector('[role="dialog"], [role="alertdialog"]')) {
        event.preventDefault(); navigate(null);
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });
  function submitChild(event: FormEvent) {
    event.preventDefault();
    const trimmed = childTitle.trim();
    if (!trimmed || Array.from(trimmed).length > 300 || busy || !writable) return;
    const requestId = childAttempts.current.get(trimmed) ?? crypto.randomUUID();
    childAttempts.current.set(trimmed, requestId);
    createChild.mutate({ title: trimmed, requestId });
  }
  const error = save.error ? normalizeError(save.error) : null;
  const conflictView = error?.code === 'CONFLICT' && error.current && typeof error.current === 'object' && 'task' in error.current && 'etag' in error.current ? error.current as TaskView : null;
  return <>
    <section className={styles.taskPage} aria-labelledby="task-page-heading">
        <button type="button" className={styles.backButton} disabled={busy} onClick={() => navigate(null)}><ArrowLeft size={17} />{backLabel}</button>
        <form onSubmit={submitSave} className={styles.cardForm} onKeyDown={event => { if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') { event.preventDefault(); submitSave(); } }}>
          <header className={styles.taskCardHeader}>
            <div className={styles.taskHeading}>
              <p className={styles.eyebrow}>{projectName}{position !== undefined && <> · <span aria-label={`Номер задачи: ${position}`}>№{position}</span></>}</p>
              <h1 id="task-page-heading" ref={headingRef} tabIndex={-1} aria-label={title.trim() || 'Без названия'}>
                {!writable ? <span>{title.trim() || 'Без названия'}</span> : editingTitle ? <textarea ref={titleInputRef} id="card-title" aria-label="Название" rows={1} className={styles.inlineTitleEditor} value={title} disabled={busy || !writable}
                  onChange={event => setTitle(event.target.value.replace(/[\r\n]+/g, ' '))}
                  onBlur={() => setEditingTitle(false)}
                  onKeyDown={event => {
                    if (event.key !== 'Enter' && event.key !== 'Escape') return;
                    if (event.nativeEvent.isComposing) { event.stopPropagation(); return; }
                    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) return;
                    event.preventDefault(); event.stopPropagation();
                    restoreTitleFocus.current = true; setEditingTitle(false);
                  }} /> : <button ref={titleButtonRef} type="button" className={styles.editableTitle} disabled={busy || !writable} aria-label="Редактировать название" onClick={() => setEditingTitle(true)}>
                  <span>{title.trim() || 'Без названия'}</span><Pencil size={18} aria-hidden="true" />
                </button>}
              </h1>
            </div>
            <div className={styles.taskMetadata}>
              <label className={styles.userTaskCheckbox} title="Требует вашего участия: агент не сможет выполнить её самостоятельно."><input type="checkbox" checked={forUser} disabled={busy || !writable} onChange={event => setForUser(event.target.checked)} />Задача для пользователя</label>
              <div className={styles.taskDeadline}>
                <label htmlFor="card-activity">Категория задачи</label>
                <select id="card-activity" className={styles.agentInput} value={activity} disabled={busy || !writable} onChange={event => setActivity(event.target.value as TaskActivity)}>
                  <option value="active">Активная</option><option value="inactive">Неактивная</option><option value="idea">Идея</option>
                </select>
                <p className={styles.agentHint}>Неактивные задачи и идеи хранятся отдельно и не попадают в Сегодня и Предстоящие.</p>
              </div>
              <div className={`${styles.taskDeadline} ${styles.taskPlannedDate}`}>
                <label htmlFor="card-planned">Плановая дата (необязательно)</label>
                <div className={styles.dateActions}><input id="card-planned" type="date" className={styles.agentInput} value={plannedOn} disabled={busy || !writable} onChange={event => setPlannedOn(event.target.value)} /><button type="button" className={styles.textButton} disabled={!plannedOn || busy || !writable} onClick={() => setPlannedOn('')}>Убрать плановую дату</button></div>
              </div>
              <div className={styles.taskDeadline}>
                <label htmlFor="card-due">Дедлайн (необязательно)</label>
                {preservedDatetime && base.task.due?.kind === 'datetime' ? <div className={styles.dateActions}>
                  <p className={styles.agentHint}>{new Date(base.task.due.at).toLocaleString('ru-RU', { timeZone: base.task.due.timezone })} · {base.task.due.timezone}</p>
                  <button type="button" className={styles.secondary} disabled={busy || !writable} onClick={() => { setReplaceDatetime(true); setDate(''); }}>Заменить на дату</button>
                  <button type="button" className={styles.textButton} disabled={busy || !writable} onClick={() => { setReplaceDatetime(true); setDate(''); }}>Убрать дедлайн</button>
                </div> : <div className={styles.dateActions}><input id="card-due" aria-label="Дедлайн (необязательно)" type="date" className={styles.agentInput} value={date} disabled={busy || !writable} onChange={event => setDate(event.target.value)} /><button type="button" className={styles.textButton} disabled={!date || busy || !writable} onClick={() => setDate('')}>Убрать дедлайн</button></div>}
              </div>
            </div>
          </header>
          {plannedAfterDue && <p className={styles.warning}>Плановая дата позже дедлайна. Вы можете сохранить её или выбрать более ранний день.</p>}
          {changedExternally && <p className={styles.warning}>Задача изменилась вне карточки. Ваш черновик сохранён; при сохранении проверим версию.</p>}
          {projectUnavailable && <p className={styles.warning}>Папка проекта недоступна. Черновик сохранён; запись временно отключена.</p>}
          {detail.error && <p className={styles.error} role="alert">{normalizeError(detail.error).message} <button type="button" className={styles.textButton} onClick={() => void detail.refetch()}>Повторить загрузку карточки</button></p>}
          {current.task.deleted_at && <p className={styles.warning}>Задача перемещена в корзину. Редактирование недоступно.</p>}
          <div className={styles.cardField}>
            <label htmlFor="card-parent">Родительская задача</label>
            <select id="card-parent" className={styles.agentInput} value={parentId} disabled={busy || !writable} onChange={event => setParentId(event.target.value)}>
              <option value="">Без родительской задачи</option>
              {parentId && !possibleParents.some(item => item.task.id === parentId) && <option value={parentId}>Родитель не загружен или недоступен</option>}
              {possibleParents.map(item => <option key={item.task.id} value={item.task.id}>{item.task.title}{requiresUser(item.task) ? ' · Для пользователя' : ''}</option>)}
            </select>
            {parent && <button type="button" className={styles.textButton} disabled={busy} onClick={() => navigate(parent)}>К родительской задаче: {parent.task.title}{' '}<UserTaskBadge task={parent.task} /></button>}
          </div>
          <div className={styles.cardField}>
            <label htmlFor="card-description">Описание</label>
            <textarea ref={descriptionRef} id="card-description" className={styles.cardDescription} value={description} disabled={busy || !writable} placeholder="Что нужно сделать и какой результат ожидается?" onChange={event => setDescription(event.target.value)} />
          </div>
          <div className={styles.cardField}>
            <label htmlFor="card-outcome">Итог</label>
            <textarea ref={outcomeRef} id="card-outcome" className={styles.cardDescription} value={outcome} disabled={busy || !writable} placeholder="Что сделано и какой результат получен?" aria-describedby="card-outcome-help" onChange={event => setOutcome(event.target.value)} />
            <p id="card-outcome-help" className={controls.outcomeHint}>Для завершения задачи заполните итог.</p>
          </div>
          {!valid && <p className={styles.fieldError} role="alert">Укажите название до 300 символов; описание и итог — до 64 КиБ каждый.</p>}
          {error && <div className={styles.error} role="alert"><strong>{error.code === 'CONFLICT' ? 'Задача уже изменилась' : 'Не удалось сохранить'}</strong><p>{error.message}</p><p>Черновик сохранён в карточке.</p>{Object.values(error.field_errors).map((message, index) => <p key={index}>{message}</p>)}{conflictView && <>
            <div className={styles.conflictCurrent}><strong>Актуальная версия</strong><p>{conflictView.task.title}</p><p className={styles.conflictDescription}>{conflictView.task.description || 'Без описания'}</p><p className={styles.conflictDescription}>Итог: {conflictView.task.outcome || 'не заполнен'}</p><p>Задача для пользователя: {requiresUser(conflictView.task) ? 'да' : 'нет'}</p><p>Категория: {activityNames[taskActivity(conflictView.task)]}</p><p>Плановая дата: {conflictView.task.planned_on ?? 'не задана'}</p><p>Дедлайн: {conflictView.task.due ? conflictView.task.due.kind === 'date' ? conflictView.task.due.date : `${conflictView.task.due.at} (${conflictView.task.due.timezone})` : 'не задан'}</p></div>
            <button type="button" className={styles.textButton} onClick={() => { accept(conflictView); queryClient.setQueryData(taskKey, conflictView); save.reset(); }}>Загрузить актуальную версию (сбросить черновик)</button>
            <button type="button" className={styles.textButton} onClick={() => {
              const changes = patch;
              accept(conflictView); queryClient.setQueryData(taskKey, conflictView);
              if (changes.title !== undefined) setTitle(changes.title);
              if (forUserChanged) setForUser(forUser);
              if (activityChanged) setActivity(activity);
              if (changes.description !== undefined) setDescription(changes.description);
              if (changes.outcome !== undefined) setOutcome(changes.outcome);
              if (changes.parent_task_id !== undefined) setParentId(changes.parent_task_id ?? '');
              if (changes.planned_on !== undefined) setPlannedOn(changes.planned_on ?? '');
              if (changes.due !== undefined) { setReplaceDatetime(true); setDate(changes.due?.kind === 'date' ? changes.due.date : ''); }
              save.reset(); setNotice('Черновик перенесён на актуальную версию. Проверьте поля и сохраните.');
            }}>Применить мой черновик к актуальной версии</button>
          </>}</div>}
          {hasChildDraft && <p className={styles.agentHint}>Перед сохранением, завершением или повторным открытием добавьте подзадачу либо очистите её черновик.</p>}
          <div className={controls.actions}>
            <button type="button" className={controls.deleteButton} disabled={busy || !writable} onClick={() => setDeleting(true)}><Trash2 size={16} aria-hidden="true" />Удалить задачу</button>
            <div className={controls.saveActions}>
              <button type="submit" className={styles.primary} disabled={!dirty || !valid || busy || !writable || hasChildDraft}>{save.isPending ? 'Сохраняем…' : 'Сохранить изменения'}</button>
              <button type="button" className={styles.secondary} disabled={!valid || busy || !writable || hasChildDraft || (base.task.status !== 'done' && !outcome.trim())} onClick={changeCompletion}>{base.task.status === 'done' ? 'Открыть задачу' : 'Завершить задачу'}</button>
            </div>
          </div>
        </form>
        <section className={styles.subtasks} aria-labelledby="subtasks-heading">
          <h3 id="subtasks-heading">Подзадачи ({children.length}{hasMore ? '+' : ''})</h3>
          <p className={styles.agentHint}>Каждая подзадача имеет собственный статус и дедлайн.</p>
          <ul className={styles.tasks}>{children.map(child => <li key={child.task.id} className={`${styles.childRow} ${styles.clickableTaskRow}`} onClick={event => { if (!busy && !(event.target as Element).closest('button, input, select, textarea, a')) navigate(child); }}>{positions.has(child.task.id) && <span className={styles.taskNumber} aria-label={`Номер задачи: ${positions.get(child.task.id)}`}>{positions.get(child.task.id)}</span>}<button type="button" className={styles.cardTaskLink} disabled={busy} onClick={() => navigate(child)}>{child.task.title}{' '}<UserTaskBadge task={child.task} /></button><span className={styles.status}>{taskCategory(child.task) === 'idea' ? 'Идея' : taskCategory(child.task) === 'inactive' ? 'Неактивная' : ({ todo: 'Нужно сделать', doing: 'В работе', waiting: 'Ожидание', done: 'Завершена', canceled: 'Отменена' })[child.task.status]}</span></li>)}</ul>
          {!children.length && <p className={styles.agentHint}>{hasMore ? 'Подзадачи могут находиться на следующих страницах.' : 'Подзадач пока нет.'}</p>}
          {hasMore && <button type="button" className={styles.secondary} disabled={loadingMore || projectUnavailable} onClick={loadMore}>Загрузить ещё задачи проекта</button>}
          <form onSubmit={submitChild} className={styles.childForm}><label htmlFor="child-title">Новая подзадача</label><div className={styles.pathField}><input id="child-title" value={childTitle} disabled={busy || !writable} onChange={event => setChildTitle(event.target.value)} placeholder="Название подзадачи" /><button type="submit" className={styles.primary} disabled={!childTitle.trim() || Array.from(childTitle.trim()).length > 300 || busy || !writable}>Добавить подзадачу</button></div></form>
          {createChild.error && <p className={styles.error} role="alert">{normalizeError(createChild.error).message}</p>}
        </section>
        <p className={styles.notice} role="status">{notice}</p>
    </section>
    {deleting && <DeleteTaskDialog view={base} hasDraft={dirty || hasChildDraft} onBusyChange={setDeleteBusy} onCancel={() => setDeleting(false)} onDeleted={() => { setDeleting(false); onNavigate(null); }} />}
    <Dialog.Root open={pendingNavigation !== null} onOpenChange={open => { if (!open) setPendingNavigation(null); }}>
      <Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog">
        <Dialog.Title className={styles.dialogTitle}>Сохранить изменения?</Dialog.Title>
        <Dialog.Description className={styles.dialogDescription}>В карточке есть несохранённый черновик.{hasChildDraft ? ' Сначала добавьте подзадачу или отмените её черновик.' : ''}</Dialog.Description>
        <div className={styles.agentActions}>
          <button type="button" className={styles.primary} disabled={!dirty || hasChildDraft || !valid || !writable || busy} onClick={() => { afterSave.current = pendingNavigation; setPendingNavigation(null); submitSave(); }}>Сохранить и продолжить</button>
          <button type="button" className={styles.secondary} onClick={() => { const next = pendingNavigation; setPendingNavigation(null); next?.action(); }}>Не сохранять</button>
          <button type="button" className={styles.secondary} onClick={() => setPendingNavigation(null)}>Остаться</button>
        </div>
      </Dialog.Content></Dialog.Portal>
    </Dialog.Root>
  </>;
}
