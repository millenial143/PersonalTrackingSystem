import { useEffect, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { getTask, normalizeError, patchTask, type ApiError, type TaskView } from './bridge';
import { cardPatch, rebaseDraft, taskDraft, validCardDraft, type CardDraft } from './cardDraft';

export function useCardAutosave(initial: TaskView, remote: TaskView | undefined, writable: boolean, paused: boolean, editingLocked = false) {
  const client = useQueryClient();
  const [base, setBase] = useState(initial), [draft, setDraft] = useState(() => taskDraft(initial));
  const [pending, setPending] = useState(false), [error, setError] = useState<ApiError | null>(null);
  const [conflict, setConflict] = useState<TaskView | null>(null);
  const baseRef = useRef(base), draftRef = useRef(draft), conflictRef = useRef(conflict), errorRef = useRef(error);
  const write = useRef<Promise<boolean> | null>(null);
  const inFlight = useRef<{ base: TaskView; draft: CardDraft } | null>(null);
  const attempts = useRef(new Map<string, string>());
  const leaveAction = useRef<{ action: (saved: TaskView) => void; rejected?: () => void } | null>(null);
  const settings = useRef({ writable, paused }); settings.current = { writable, paused };
  const taskKey = ['task', initial.task.project_id, initial.task.id];
  function updateError(value: ApiError | null) { errorRef.current = value; setError(value); }
  function updateConflict(value: TaskView | null) { conflictRef.current = value; setConflict(value); }
  function replace(nextBase: TaskView, nextDraft = taskDraft(nextBase)) {
    baseRef.current = nextBase; draftRef.current = nextDraft; setBase(nextBase); setDraft(nextDraft);
  }
  function change<K extends keyof CardDraft>(key: K, value: CardDraft[K]) {
    const next = { ...draftRef.current, [key]: value }; draftRef.current = next; setDraft(next);
  }
  function accept(fresh: TaskView) {
    replace(fresh); updateConflict(null); updateError(null); client.setQueryData(taskKey, fresh);
  }
  const refreshLists = () => {
    // Keep the loaded order (and card number) visible while the fresh pages arrive.
    void client.invalidateQueries({ queryKey: ['tasks', initial.task.project_id], exact: true });
    void client.invalidateQueries({ queryKey: ['dashboard'] });
  };
  async function save(manual = false, finishTitle = false): Promise<boolean> {
    if (write.current) return write.current;
    const snapshot = baseRef.current, editing = draftRef.current;
    const sent = finishTitle ? { ...editing, title: editing.title.trim() } : editing;
    const changes = cardPatch(snapshot, sent);
    if (!validCardDraft(editing)) return false;
    if (finishTitle && conflictRef.current) return false;
    if (!Object.keys(changes).length) {
      if (finishTitle && sent.title !== editing.title && !conflictRef.current) change('title', sent.title);
      return true;
    }
    if (!settings.current.writable || settings.current.paused || conflictRef.current || (!manual && errorRef.current)) return false;
    const key = JSON.stringify([snapshot.etag, changes]);
    const requestId = attempts.current.get(key) ?? crypto.randomUUID(); attempts.current.set(key, requestId);
    setPending(true); updateError(null); inFlight.current = { base: snapshot, draft: sent };
    const operation = (async () => {
      try {
        const saved = await patchTask(snapshot, changes, requestId);
        await client.cancelQueries({ queryKey: taskKey, exact: true });
        const nextDraft = rebaseDraft(editing, draftRef.current, saved);
        replace(saved, nextDraft);
        // A poll can already have seen another write after ours. Keep that choice visible.
        if (conflictRef.current?.etag === saved.etag) updateConflict(null);
        if (!conflictRef.current) client.setQueryData(taskKey, saved);
        refreshLists();
        return !conflictRef.current;
      } catch (reason) {
        const failure = normalizeError(reason); updateError(failure);
        if (failure.code === 'CONFLICT') {
          let fresh = failure.current && typeof failure.current === 'object' && 'task' in failure.current && 'etag' in failure.current ? failure.current as TaskView : null;
          if (!fresh) { try { fresh = await getTask(snapshot.task.project_id, snapshot.task.id); } catch { /* Keep the original write error. */ } }
          if (fresh && fresh.task.revision >= baseRef.current.task.revision && (!conflictRef.current || fresh.task.revision >= conflictRef.current.task.revision)) {
            if (!Object.keys(cardPatch(fresh, draftRef.current)).length) { accept(fresh); refreshLists(); return true; }
            updateConflict(fresh); client.setQueryData(taskKey, fresh);
          }
        }
        return false;
      } finally { write.current = null; inFlight.current = null; setPending(false); }
    })();
    write.current = operation;
    return operation;
  }
  function rejectLeave() {
    const next = leaveAction.current; leaveAction.current = null;
    next?.rejected?.();
  }
  async function flushLeave(action: (saved: TaskView) => void, rejected?: () => void) {
    leaveAction.current?.rejected?.();
    leaveAction.current = { action, rejected };
    if (write.current && !await write.current) { rejectLeave(); return; }
    while (Object.keys(cardPatch(baseRef.current, draftRef.current)).length || (settings.current.writable && draftRef.current.title !== draftRef.current.title.trim())) {
      if (!await save(true, true)) { rejectLeave(); return; }
    }
    if (conflictRef.current || settings.current.paused) { rejectLeave(); return; }
    const next = leaveAction.current; leaveAction.current = null; next?.action(baseRef.current);
  }
  function requestLeave(action: (saved: TaskView) => void, rejected?: () => void) { void flushLeave(action, rejected); }
  async function saveMine() {
    const selected = conflictRef.current; if (!selected || write.current || !settings.current.writable) return;
    // Check once more before the explicit overwrite choice; a later writer requires another choice.
    setPending(true);
    try {
      const latest = await getTask(selected.task.project_id, selected.task.id);
      if (latest.etag !== selected.etag || conflictRef.current?.etag !== selected.etag) {
        if (latest.task.revision >= baseRef.current.task.revision && (!conflictRef.current || latest.task.revision >= conflictRef.current.task.revision) && latest.etag !== selected.etag) { updateConflict(latest); client.setQueryData(taskKey, latest); }
        return;
      }
      const next = rebaseDraft(taskDraft(baseRef.current), draftRef.current, latest);
      replace(latest, next); updateConflict(null); updateError(null); client.setQueryData(taskKey, latest);
      await save(true);
    } catch (reason) { updateError(normalizeError(reason)); }
    finally { setPending(false); }
  }
  function acceptRemote() { if (conflictRef.current && !pending) accept(conflictRef.current); }
  useEffect(() => {
    if (!remote || remote.etag === baseRef.current.etag || remote.task.revision < baseRef.current.task.revision || (conflictRef.current && remote.task.revision < conflictRef.current.task.revision)) return;
    const dirty = Object.keys(cardPatch(baseRef.current, draftRef.current)).length > 0;
    if (!dirty && !write.current) { accept(remote); return; }
    if (!Object.keys(cardPatch(remote, draftRef.current)).length && !write.current) { accept(remote); return; }
    // Polling may observe this very request before its response arrives.
    if (inFlight.current) {
      const { base: previous, draft: sent } = inFlight.current;
      if (!Object.keys(cardPatch(remote, sent)).length) return;
      if (sent.recurrence && sent.status === 'done' && previous.task.status !== 'done'
        && remote.task.revision === previous.task.revision + 1 && remote.task.status === 'todo'
        && !remote.task.outcome && remote.task.planned_on && previous.task.planned_on
        && remote.task.planned_on > previous.task.planned_on) {
        const observed = taskDraft(remote);
        const advanced = { ...sent, status: observed.status, plannedDates: observed.plannedDates, outcome: observed.outcome };
        if (!Object.keys(cardPatch(remote, advanced)).length) return;
      }
    }
    updateConflict(remote);
  }, [remote]);
  const callbacks = useRef({ save, requestLeave }); callbacks.current = { save, requestLeave };
  useEffect(() => { const timer = window.setInterval(() => { if (!conflictRef.current && !errorRef.current && !settings.current.paused) void callbacks.current.save(); }, 1000); return () => window.clearInterval(timer); }, []);
  function changeWhileEditable<K extends keyof CardDraft>(key: K, value: CardDraft[K]) {
    if (!editingLocked) change(key, value);
  }
  return { base, draft, change: changeWhileEditable, pending, error, conflict, save, requestLeave, saveMine, acceptRemote, dirty: Object.keys(cardPatch(base, draft)).length > 0, valid: validCardDraft(draft) };
}
