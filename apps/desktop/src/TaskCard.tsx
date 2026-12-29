import { useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, Ref } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, Pencil, Trash2, X } from 'lucide-react';
import { createTask, getTask, normalizeError } from './bridge';
import type { ProjectView, TaskView } from './bridge';
import { descendantIds } from './hierarchy';
import rows from './TaskRows.module.css';
import styles from './App.module.css';
import { requiresUser, TaskBadges } from './userTask';
import { completedNewestFirst, projectTaskPositions } from './TaskList';
import { taskCategory, type TaskActivity } from './taskActivity';
import { useCardAutosave } from './useCardAutosave';
import { nextTaskTitle } from './cardDraft';
import { Tooltip } from './Tooltip';
import { useCardWindowClose } from './cardWindowClose';
import { DeleteTaskDialog } from './DeleteTaskDialog';
import controls from './TaskControls.module.css';
import { DatePicker } from './PlannedDates';
import { futureRecurrence, recurrenceOccurrence, recurrenceRule, useCalendarClock } from './recurrence';
import { NextRecurrenceDate, RecurrenceDetails, RecurrenceSettings } from './RecurrenceSettings';
import { formatDate } from './plannedDates';
import { TaskVersionComparison } from './TaskVersionComparison';

export type TaskCardHandle = { requestLeave: (action: (saved: TaskView) => void, rejected?: () => void) => void };

export function TaskCard({ view, views, canWrite, projectUnavailable = false, hasMore, projectListComplete = !hasMore, loadingMore, loadMore, onNavigate, navigationRef, projectName, timezone = Intl.DateTimeFormat().resolvedOptions().timeZone, backLabel = 'Назад к пространству', onBusyChange, initialEditTitle = false, moveTargets = [], movePending = false, onMoveProject }: {
  view: TaskView; views: TaskView[]; canWrite: boolean; projectUnavailable?: boolean; hasMore: boolean; loadingMore: boolean;
  loadMore: () => void; onNavigate: (view: TaskView | null, editTitle?: boolean) => void; navigationRef: Ref<TaskCardHandle>; projectName: string;
  timezone?: string; backLabel?: string; onBusyChange?: (busy: boolean) => void; projectListComplete?: boolean; initialEditTitle?: boolean;
  moveTargets?: ProjectView[]; movePending?: boolean; onMoveProject?: (projectId: string) => void;
}) {
  const queryClient = useQueryClient();
  const taskKey = ['task', view.task.project_id, view.task.id];
  const detail = useQuery({ queryKey: taskKey, queryFn: () => getTask(view.task.project_id, view.task.id), enabled: !projectUnavailable, refetchInterval: 2000, refetchIntervalInBackground: false });
  const current = detail.data ?? view;
  const [deleting, setDeleting] = useState(false);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [moveTargetId, setMoveTargetId] = useState('');
  const moveTarget = moveTargets.find(project => project.project_id === moveTargetId);
  const occurrence = recurrenceOccurrence(current.task);
  const now = useCalendarClock();
  const writable = !occurrence && canWrite && !projectUnavailable && current.availability === 'available' && !current.task.deleted_at && !detail.error;
  const editor = useCardAutosave(view, detail.data, writable, deleting || deleteBusy, movePending);
  const { base, draft, dirty, valid } = editor;
  const completedAt = ['done', 'canceled'].includes(base.task.status) ? base.task.completed_at ?? null : null;
  const { title, description, outcome, forUser, fromAgent, activity, parentId, plannedDates, recurrence } = draft;
  const recurrenceChanged = JSON.stringify(recurrence) !== JSON.stringify(recurrenceRule(base.task));
  const nextRepeatDay = recurrenceChanged ? undefined : base.task.planned_on ?? undefined;
  const canComplete = base.task.status === 'done' || (recurrence
    ? Boolean(nextRepeatDay) && !futureRecurrence(base.task, now)
    : Boolean(outcome.trim()));
  const setTitle = (value: string) => editor.change('title', value);
  const setDescription = (value: string) => editor.change('description', value);
  const setOutcome = (value: string) => editor.change('outcome', value);
  const setForUser = (value: boolean) => editor.change('forUser', value);
  const setFromAgent = (value: boolean) => editor.change('fromAgent', value);
  const setActivity = (value: TaskActivity) => editor.change('activity', value);
  const setParentId = (value: string) => editor.change('parentId', value);
  const setPlannedDates = (value: string[]) => editor.change('plannedDates', value);
  const setDate = (value: string) => editor.change('due', value ? { kind: 'date', date: value } : null);
  const date = draft.due?.kind === 'date' ? draft.due.date : '';
  const preservedDatetime = draft.due?.kind === 'datetime';
  const headingRef = useRef<HTMLHeadingElement>(null);
  const titleButtonRef = useRef<HTMLButtonElement>(null);
  const titleInputRef = useRef<HTMLTextAreaElement>(null);
  const descriptionRef = useRef<HTMLTextAreaElement>(null);
  const outcomeRef = useRef<HTMLTextAreaElement>(null);
  const [editingTitle, setEditingTitle] = useState(true);
  const selectInitialTitle = useRef(initialEditTitle);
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
      if (editor) editor.setSelectionRange(selectInitialTitle.current ? 0 : editor.value.length, editor.value.length);
      selectInitialTitle.current = false;
    } else if (restoreTitleFocus.current) {
      restoreTitleFocus.current = false;
      titleButtonRef.current?.focus();
    }
  }, [editingTitle]);
  useEffect(() => { if (!writable) headingRef.current?.focus({ preventScroll: true }); window.scrollTo({ top: 0 }); }, []);
  const blockedParents = useMemo(() => descendantIds(views, view.task.id), [views, view.task.id]);
  const possibleParents = views.filter(item => !blockedParents.has(item.task.id) && !recurrenceOccurrence(item.task));
  const children = views.filter(item => item.task.parent_task_id === view.task.id && !recurrenceOccurrence(item.task) && (taskCategory(item.task) !== 'active' || !futureRecurrence(item.task, now)));
  const history = completedNewestFirst(views.filter(item => !item.task.deleted_at && recurrenceOccurrence(item.task)?.series_id === view.task.id));
  const series = occurrence && views.find(item => item.task.id === occurrence.series_id && !item.task.deleted_at);
  const positions = useMemo(() => projectTaskPositions(views, projectListComplete, now), [views, projectListComplete, now]);
  const position = positions.get(view.task.id);
  const parent = views.find(item => item.task.id === parentId);
  const dueDay = draft.due?.kind === 'datetime'
    ? new Intl.DateTimeFormat('sv-SE', { timeZone: timezone, calendar: 'gregory', year: 'numeric', month: '2-digit', day: '2-digit' }).format(new Date(draft.due.at))
    : date;
  const plannedAfterDue = Boolean(dueDay && (recurrence ? nextRepeatDay && nextRepeatDay > dueDay : plannedDates.some(day => day > dueDay)));

  const childAttempt = useRef<{ title: string; requestId: string } | null>(null);
  const createChild = useMutation({
    mutationFn: ({ title: newTitle, requestId }: { title: string; requestId: string }) => createTask(view.task.project_id, newTitle, requestId, { parent_task_id: view.task.id }),
    onSuccess: async saved => {
      childAttempt.current = null;
      await queryClient.resetQueries({ queryKey: ['tasks', view.task.project_id], exact: true });
      await queryClient.invalidateQueries({ queryKey: ['dashboard'] });
      onNavigate(saved, true);
    },
  });
  const busy = editor.pending || createChild.isPending || deleteBusy;
  useEffect(() => { onBusyChange?.(busy); return () => onBusyChange?.(false); }, [busy, onBusyChange]);
  function submitSave(event?: FormEvent) { event?.preventDefault(); navigate(null); }
  function changeCompletion() {
    if (!valid || busy || !writable || editor.conflict || !canComplete) return;
    const reopen = base.task.status === 'done';
    editor.change('status', reopen ? 'todo' : 'done');
    if (reopen || recurrence) void editor.save(true, Boolean(recurrence)); else editor.requestLeave(() => onNavigate(null));
  }
  function requestLeave(action: (saved: TaskView) => void, rejected?: () => void) {
    if (createChild.isPending || deleteBusy || deleting) { rejected?.(); return; }
    editor.requestLeave(action, rejected);
  }
  useImperativeHandle(navigationRef, () => ({ requestLeave }));
  const closeError = useCardWindowClose(requestLeave);
  function navigate(target: TaskView | null) { if (!movePending) requestLeave(() => onNavigate(target)); }
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (!movePending && event.key === 'Escape' && !event.defaultPrevented && !document.querySelector('[role="dialog"], [role="alertdialog"]')) {
        event.preventDefault(); navigate(null);
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });
  function submitChild() {
    if (busy || !writable) return;
    requestLeave(() => {
      const attempt = childAttempt.current ?? { title: nextTaskTitle(views), requestId: crypto.randomUUID() };
      childAttempt.current = attempt;
      createChild.mutate(attempt);
    });
  }
  const error = editor.error;
  const conflictView = editor.conflict;
  return <>
    <section className={styles.taskPage} aria-labelledby="task-page-heading">
        <button tabIndex={-1} type="button" className={styles.backButton} onClick={() => navigate(null)}><ArrowLeft size={17} />{backLabel}</button>
        <form onSubmit={submitSave} className={styles.cardForm} onKeyDown={event => { if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') { event.preventDefault(); submitSave(); } }}>
          {conflictView && <div className={`${styles.warning} ${styles.conflictBanner}`} role="alert"><strong>Ваша версия отличается от обновлённой. Какую сохранить?</strong>
            <TaskVersionComparison base={base} draft={draft} remote={conflictView} views={views} />
            <div className={styles.conflictActions}>
            <button tabIndex={-1} type="button" className={styles.secondary} disabled={busy || !valid || !writable} onClick={() => void editor.saveMine()}>Сохранить мои правки</button>
            <button tabIndex={-1} type="button" className={styles.secondary} disabled={busy} onClick={editor.acceptRemote}>Принять обновлённую</button>
            </div>
          </div>}
          <header className={styles.taskCardHeader}>
            <div className={styles.taskHeading}>
              <p className={styles.eyebrow}>{projectName}{position !== undefined && <> · <span aria-label={`Номер задачи: ${position}`}>№{position}</span></>}</p>
              {base.task.created_at && <p><time dateTime={base.task.created_at}>Создана: {new Date(base.task.created_at).toLocaleDateString('ru-RU', { timeZone: timezone, day: '2-digit', month: '2-digit', year: 'numeric' })}</time></p>}
              {completedAt && <p><time dateTime={completedAt}>Завершена: {new Date(completedAt).toLocaleDateString('ru-RU', { timeZone: timezone, day: '2-digit', month: '2-digit', year: 'numeric' })}</time></p>}
              <h1 id="task-page-heading" ref={headingRef} tabIndex={-1} aria-label={title.trim() || 'Без названия'}>
                {!writable ? <span>{title.trim() || 'Без названия'}</span> : editingTitle ? <><span aria-hidden="true" className={styles.titleMeasure}>{title || ' '}</span><Pencil size={15} aria-hidden="true" className={styles.titleEditingMark} onPointerDown={event => event.preventDefault()} /><textarea ref={titleInputRef} id="card-title" aria-label="Название" rows={1} className={styles.inlineTitleEditor} value={title} disabled={!writable || createChild.isPending || deleteBusy}
                  onChange={event => setTitle(event.target.value.replace(/[\r\n]+/g, ' '))}
                  onBlur={() => setEditingTitle(false)}
                  onKeyDown={event => {
                    if (event.key === 'Tab' && !event.shiftKey) { event.preventDefault(); event.stopPropagation(); descriptionRef.current?.focus(); return; }
                    if (event.key !== 'Enter' && event.key !== 'Escape') return;
                    if (event.nativeEvent.isComposing) { event.stopPropagation(); return; }
                    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) return;
                    event.preventDefault(); event.stopPropagation();
                    restoreTitleFocus.current = true; setEditingTitle(false);
                  }} /></> : <button tabIndex={-1} ref={titleButtonRef} type="button" className={styles.editableTitle} disabled={!writable || createChild.isPending || deleteBusy} aria-label="Редактировать название" onClick={() => setEditingTitle(true)}>
                  <span>{title.trim() || 'Без названия'}</span><Pencil size={18} aria-hidden="true" />
                </button>}
              </h1>
            </div>
            <div className={styles.taskMetadata}>
              <div className={styles.cardSchedule}>
                <div className={styles.cardFlags}>
                  <Tooltip content="Требует вашего участия: агент не сможет выполнить её самостоятельно."><label className={styles.userTaskCheckbox}><input type="checkbox" checked={forUser} disabled={!writable || createChild.isPending || deleteBusy} onChange={event => setForUser(event.target.checked)} />Задача для пользователя</label></Tooltip>
                  <Tooltip content="Создана агентом. Пометку можно изменить вручную."><label className={styles.userTaskCheckbox}><input type="checkbox" checked={fromAgent} disabled={!writable || createChild.isPending || deleteBusy} onChange={event => setFromAgent(event.target.checked)} />Задача от агента</label></Tooltip>
                </div>
                <div className={`${styles.taskMetadataRow} ${styles.compactDates}`}>
                  {recurrence ? <NextRecurrenceDate day={nextRepeatDay} /> : <div className={`${styles.taskDeadline} ${styles.taskPlannedDate}`}>
                    <label htmlFor="card-planned">Плановая дата (необязательно)</label>
                    <DatePicker value={plannedDates} onChange={setPlannedDates} disabled={!writable || createChild.isPending || deleteBusy} />
                  </div>}
                  <div className={styles.taskDeadline}>
                    <label htmlFor="card-due">Дедлайн (необязательно)</label>
                    {preservedDatetime && draft.due?.kind === 'datetime' ? <div className={styles.dateActions}>
                      <p className={styles.agentHint}>{new Date(draft.due.at).toLocaleString('ru-RU', { timeZone: draft.due.timezone })} · {draft.due.timezone}</p>
                      <button tabIndex={-1} type="button" className={styles.secondary} disabled={!writable || createChild.isPending || deleteBusy} onClick={() => { setDate(''); }}>Заменить на дату</button>
                      <button tabIndex={-1} type="button" className={`${styles.dateClearButton} ${styles.dateClearPopulated}`} aria-label="Убрать дедлайн" disabled={!writable || createChild.isPending || deleteBusy} onClick={() => setDate('')}><X size={17} aria-hidden="true" /></button>
                    </div> : <DatePicker deadline value={date ? [date] : []} onChange={days => setDate(days[0] ?? '')} disabled={!writable || createChild.isPending || deleteBusy} />}
                  </div>
                </div>
              </div>
              <div className={styles.cardProperties}>
                {!occurrence && (base.task.source
                  ? <p className={styles.agentHint}>Повторение календарной задачи задаётся в календаре.</p>
                  : <RecurrenceSettings rule={recurrence} timezone={timezone} now={now} planned={plannedDates[0]}
                      disabled={!writable || createChild.isPending || deleteBusy || draft.status === 'done' || (base.task.status === 'canceled' && !recurrence)} onChange={value => editor.change('recurrence', value)} />)}
                <div className={styles.taskDeadline}>
                  <Tooltip className={styles.metadataLabel} content="Неактивные задачи и идеи хранятся отдельно и не попадают в Сегодня и Предстоящие."><label htmlFor="card-activity">Категория задачи</label></Tooltip>
                  <select id="card-activity" className={styles.agentInput} value={activity} disabled={!writable || createChild.isPending || deleteBusy} onChange={event => setActivity(event.target.value as TaskActivity)}>
                    <option value="active">Активная</option><option value="inactive">Неактивная</option><option value="idea">Идея</option>
                  </select>
                </div>
                <div className={styles.taskDeadline}>
                  <label htmlFor="card-parent">Родительская задача</label>
                  <select id="card-parent" className={styles.agentInput} value={parentId} disabled={!writable || createChild.isPending || deleteBusy} onChange={event => setParentId(event.target.value)}>
                    <option value="">Без родительской задачи</option>
                    {parentId && !possibleParents.some(item => item.task.id === parentId) && <option value={parentId}>Родитель не загружен или недоступен</option>}
                    {possibleParents.map(item => <option key={item.task.id} value={item.task.id}>{item.task.title}{requiresUser(item.task) ? ' · Для пользователя' : ''}</option>)}
                  </select>
                  {parent && <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => navigate(parent)}>К родительской задаче: {parent.task.title}{' '}<TaskBadges task={parent.task} /></button>}
                </div>
              </div>
              {!occurrence && !base.task.source && recurrence && <RecurrenceDetails key={recurrence.kind} rule={recurrence}
                disabled={!writable || createChild.isPending || deleteBusy || draft.status === 'done'} onChange={value => editor.change('recurrence', value)} />}
            </div>
          </header>
          {plannedAfterDue && <p className={styles.warning}>Плановая дата позже дедлайна. Вы можете сохранить её или выбрать более ранний день.</p>}
          {projectUnavailable && <p className={styles.warning}>Папка пространства недоступна. Черновик сохранён; запись временно отключена.</p>}
          {closeError && <p className={styles.error} role="alert">{closeError}</p>}
          {detail.error && <p className={styles.error} role="alert">{normalizeError(detail.error).message} <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => void detail.refetch()}>Повторить загрузку карточки</button></p>}
          {current.task.deleted_at && <p className={styles.warning}>Задача перемещена в корзину. Редактирование недоступно.</p>}
          <div className={styles.cardField}>
            <label htmlFor="card-description" className={styles.descriptionLabel}>Описание</label>
            <textarea ref={descriptionRef} id="card-description" className={styles.cardDescription} value={description} disabled={!writable || createChild.isPending || deleteBusy} placeholder="Что нужно сделать и какой результат ожидается?" onChange={event => setDescription(event.target.value)} onKeyDown={event => { if (event.key === 'Tab' && event.shiftKey && writable) { event.preventDefault(); event.stopPropagation(); setEditingTitle(true); } }} />
          </div>
          <div className={styles.cardField}>
            {occurrence ? <label htmlFor="card-outcome">Итог</label> : <Tooltip content={recurrence ? 'Для повторяющейся задачи итог необязателен.' : 'Для завершения задачи заполните итог.'}><label htmlFor="card-outcome">Итог</label></Tooltip>}
            <textarea ref={outcomeRef} id="card-outcome" className={styles.cardDescription} value={outcome} disabled={!writable || createChild.isPending || deleteBusy} placeholder="Что сделано и какой результат получен?" onChange={event => setOutcome(event.target.value)} />
          </div>
          {!valid && <p className={styles.fieldError} role="alert">Укажите название до 300 символов; описание и итог — до 64 КиБ каждый.</p>}
          {error && !conflictView && <div className={styles.error} role="alert"><strong>Не удалось сохранить</strong><p>{error.message}</p><p>Черновик сохранён в карточке.</p>{Object.values(error.field_errors).map((message, index) => <p key={index}>{message}</p>)}<button tabIndex={-1} type="button" className={styles.textButton} disabled={busy || !valid || !writable} onClick={() => void editor.save(true)}>Повторить сохранение</button></div>}
          {onMoveProject && writable && moveTargets.length > 0 && <div className={styles.cardField}>
            <label htmlFor="card-move-project">Перенести в пространство</label>
            <div className={styles.moveProjectControls}>
              <select id="card-move-project" className={styles.agentInput} value={moveTarget?.project_id ?? ''} aria-describedby="card-move-hint"
                disabled={movePending} onChange={event => setMoveTargetId(event.target.value)}>
                <option value="">Выберите пространство</option>
                {moveTargets.map(project => <option key={project.project_id} value={project.project_id}>{project.name}</option>)}
              </select>
              <button tabIndex={-1} type="button" className={styles.secondary} disabled={!moveTarget || !valid || busy || movePending || Boolean(conflictView)}
                onClick={() => { if (moveTarget) onMoveProject(moveTarget.project_id); }}>Перенести задачу</button>
            </div>
            <p id="card-move-hint" className={styles.agentHint}>Подзадачи и история повторений тоже переедут. Связь с родительской задачей в исходном пространстве снимется.</p>
          </div>}
          {!occurrence && <div className={`${controls.actions} ${styles.cardFooter}`}>
            <button tabIndex={-1} type="button" className={controls.deleteButton} disabled={busy || !writable} onClick={() => setDeleting(true)}><Trash2 size={16} aria-hidden="true" />Удалить задачу</button>
            <div className={controls.saveActions}>
              <button tabIndex={-1} type="button" className={styles.secondary} disabled={!valid || busy || !writable || Boolean(conflictView) || !canComplete} onClick={changeCompletion}>{base.task.status === 'done' ? 'Открыть задачу' : 'Завершить задачу'}</button>
            </div>
          </div>}
        </form>
        {occurrence && <p className={styles.agentHint}>Повторение за <time dateTime={occurrence.scheduled_on}>{formatDate(occurrence.scheduled_on)}</time>
          {series && <> · <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => navigate(series)}>К расписанию задачи</button></>}
        </p>}
        {!occurrence && (recurrence || history.length > 0) && <section className={styles.subtasks} aria-labelledby="recurrence-history-heading">
          <h3 id="recurrence-history-heading">История повторений ({history.length}{hasMore ? '+' : ''})</h3>
          <ul className={styles.tasks}>{history.map(item => {
            const occurrenceDay = recurrenceOccurrence(item.task)!.scheduled_on;
            return <li key={item.task.id} className={`${styles.childRow} ${rows.row} ${rows.singleAction}`}><button tabIndex={-1} type="button" className={`${styles.cardTaskLink} ${rows.title}`} onClick={() => navigate(item)}>
              <time dateTime={occurrenceDay}>{formatDate(occurrenceDay)}</time> · {item.task.title}
            </button></li>;
          })}</ul>
          {!history.length && <p className={styles.agentHint}>{hasMore ? 'История может находиться на следующих страницах.' : 'Завершённых повторений пока нет.'}</p>}
          {hasMore && <button tabIndex={-1} type="button" className={styles.secondary} disabled={loadingMore || projectUnavailable} onClick={loadMore}>Загрузить ещё для истории</button>}
        </section>}
        {!occurrence && <section className={styles.subtasks} aria-labelledby="subtasks-heading">
          <Tooltip content="Каждая подзадача имеет собственный статус и дедлайн."><h3 id="subtasks-heading">Подзадачи ({children.length}{hasMore ? '+' : ''})</h3></Tooltip>
          <ul className={styles.tasks}>{children.map(child => <li key={child.task.id} className={`${rows.row} ${styles.childRow} ${styles.clickableTaskRow}`} onClick={event => { if (!(event.target as Element).closest('button, input, select, textarea, a')) navigate(child); }}>{positions.has(child.task.id) && <span className={styles.taskNumber} aria-label={`Номер задачи: ${positions.get(child.task.id)}`}>{positions.get(child.task.id)}</span>}<button tabIndex={-1} type="button" className={`${styles.cardTaskLink} ${rows.title}`} onClick={() => navigate(child)}>{child.task.title}{' '}<TaskBadges task={child.task} /></button><span className={`${styles.status} ${rows.status}`}>{taskCategory(child.task) === 'idea' ? 'Идея' : taskCategory(child.task) === 'inactive' ? 'Неактивная' : ({ todo: 'Нужно сделать', doing: 'В работе', waiting: 'Ожидание', done: 'Завершена', canceled: 'Отменена' })[child.task.status]}</span></li>)}</ul>
          {!children.length && <p className={styles.agentHint}>{hasMore ? 'Подзадачи могут находиться на следующих страницах.' : 'Подзадач пока нет.'}</p>}
          {hasMore && <button tabIndex={-1} type="button" className={styles.secondary} disabled={loadingMore || projectUnavailable} onClick={loadMore}>Загрузить ещё задачи пространства</button>}
          <button tabIndex={-1} type="button" className={styles.primary} disabled={busy || !writable || Boolean(conflictView)} onClick={submitChild}>Добавить подзадачу</button>
          {createChild.error && <p className={styles.error} role="alert">{normalizeError(createChild.error).message}</p>}
        </section>}
        <p className={styles.notice} role="status">{editor.pending ? 'Сохраняем…' : ''}</p>
    </section>
    {deleting && <DeleteTaskDialog view={base} hasDraft={dirty} onBusyChange={setDeleteBusy} onCancel={() => setDeleting(false)} onDeleted={() => { setDeleting(false); onNavigate(null); }} />}
  </>;
}
