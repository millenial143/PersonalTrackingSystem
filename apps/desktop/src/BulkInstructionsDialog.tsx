import { useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import * as Dialog from '@radix-ui/react-dialog';
import { ChevronDown, X } from 'lucide-react';
import type { InstructionInspection, InstructionSettingsV2 } from '../../../packages/contracts';
import { applyInstructions, bootstrap, getInstructions, getInstructionsStatus, normalizeError } from './bridge';
import type { InstructionPublishRequest, ProjectView } from './bridge';
import { projectParents } from './hierarchy';
import styles from './App.module.css';
import bulk from './BulkInstructionsDialog.module.css';

type Row = { project: ProjectView; inspection?: InstructionInspection; message: string };
type Result = { ok: boolean; message: string };
type Attempt = { request: InstructionPublishRequest; retryable: boolean };
const statusLabels: Record<InstructionInspection['status'], string> = {
  missing: 'Файл будет создан или дополнен', outdated: 'Инструкции будут обновлены', current: 'Уже актуально',
  conflict: 'Файл требует проверки', unavailable: 'Папка недоступна', read_only: 'Файл только для чтения', excluded: 'Обновление недоступно',
};
const protectedMessage = 'Пространство защищено от общего обновления';

export function BulkInstructionsDialog({ template, disabled = false, onClose }: {
  template: InstructionSettingsV2; disabled?: boolean; onClose: () => void;
}) {
  const client = useQueryClient();
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [results, setResults] = useState<Record<string, Result>>({});
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const attempts = useRef(new Map<string, Attempt>());
  const preview = useQuery({
    queryKey: ['instructions-bulk-preview', template.etag], staleTime: 0, retry: false, refetchOnWindowFocus: false,
    queryFn: async () => {
      const catalog = await bootstrap();
      const rows: Row[] = [];
      for (let offset = 0; offset < catalog.projects.length; offset += 4) {
        rows.push(...await Promise.all(catalog.projects.slice(offset, offset + 4).map(async project => {
          try {
            const inspection = await getInstructionsStatus(project.project_id, { kind: 'bulk', global_etag: template.etag });
            const message = inspection.protected ? protectedMessage
              : inspection.action === 'clear' ? 'Управляемый блок будет очищен'
                : inspection.message || statusLabels[inspection.status];
            return { project, inspection, message };
          } catch (error) { return { project, message: normalizeError(error).message }; }
        })));
      }
      return { rows, personalId: catalog.personal_project_id };
    },
  });
  const rows = preview.data?.rows ?? [];
  const children = useMemo(() => {
    const parents = projectParents(rows.map(row => row.project), preview.data?.personalId);
    const groups = new Map<string | null, Row[]>();
    for (const row of rows) {
      const parent = parents.get(row.project.project_id) ?? null;
      groups.set(parent, [...(groups.get(parent) ?? []), row]);
    }
    return groups;
  }, [preview.data]);
  function selectable(row: Row) {
    const id = row.project.project_id;
    return !results[id]?.ok && !attempts.current.has(id) && !row.inspection?.protected
      && Boolean(row.inspection?.ticket && row.inspection.action !== 'none');
  }
  const selectedRows = rows.filter(row => selected.has(row.project.project_id) && selectable(row));
  const clearSelection = selectedRows.length > 0 && selectedRows.every(row => row.inspection?.action === 'clear');
  const retries = [...attempts.current.values()].filter(attempt => attempt.retryable);
  function toggle(id: string) { setSelected(previous => { const next = new Set(previous); if (next.has(id)) next.delete(id); else next.add(id); return next; }); }
  function deselect(id: string) { setSelected(previous => { const next = new Set(previous); next.delete(id); return next; }); }

  async function send(batch: Attempt[]) {
    let succeeded = 0; let failed = 0;
    for (const attempt of batch) {
      const id = attempt.request.ticket.project_id;
      attempts.current.set(id, attempt);
      deselect(id);
      try {
        await applyInstructions(attempt.request);
        attempts.current.delete(id); succeeded++;
        setResults(previous => ({ ...previous, [id]: { ok: true, message: 'Обновлено' } }));
      } catch (cause) {
        const error = normalizeError(cause); failed++;
        attempt.retryable = error.retryable;
        setResults(previous => ({ ...previous, [id]: { ok: false, message: error.message } }));
      }
    }
    setNotice(`Обновлено: ${succeeded}. Не обновлено: ${failed}.`);
    void client.invalidateQueries({ queryKey: ['instructions-status'] });
  }
  async function applySelected() {
    if (busy || disabled || preview.isFetching || preview.error || selectedRows.length === 0) return;
    setBusy(true); setNotice('');
    try {
      const latest = await getInstructions();
      if (latest.etag !== template.etag) { setNotice('Общий шаблон изменился. Закройте это окно и откройте выбор пространств заново.'); return; }
      await send(selectedRows.flatMap(row => {
        const ticket = row.inspection?.ticket;
        return ticket ? [{ request: { ticket, request_id: crypto.randomUUID() }, retryable: true }] : [];
      }));
    } catch (cause) { setNotice(normalizeError(cause).message); }
    finally { setBusy(false); }
  }
  async function retry() {
    if (busy || disabled || !retries.length) return;
    setBusy(true); setNotice('');
    try { await send(retries); }
    finally { setBusy(false); }
  }
  async function refresh() {
    if (busy || disabled) return;
    const updated = await preview.refetch();
    if (updated.error) return;
    for (const [id, attempt] of attempts.current) if (!attempt.retryable) attempts.current.delete(id);
    setResults(previous => Object.fromEntries(Object.entries(previous).filter(([id, result]) => result.ok || attempts.current.has(id))));
    setSelected(previous => new Set(updated.data?.rows.filter(row => previous.has(row.project.project_id) && !row.inspection?.protected && row.inspection?.ticket).map(row => row.project.project_id)));
    setNotice('');
  }
  const locked = busy || disabled;
  const selectionLocked = locked || preview.isFetching || Boolean(preview.error);
  function renderRows(parent: string | null) {
    return <ul className={bulk.tree}>{(children.get(parent) ?? []).map(row => {
      const id = row.project.project_id; const nested = children.has(id); const open = expanded.has(id); const result = results[id];
      const isProtected = row.inspection?.protected;
      return <li key={id}><div className={bulk.row}>
        {nested ? <button tabIndex={-1} type="button" className={styles.treeToggle} disabled={busy} aria-expanded={open} aria-label={`${open ? 'Свернуть' : 'Развернуть'} пространство: ${row.project.name}`} onClick={() => setExpanded(previous => { const next = new Set(previous); if (next.has(id)) next.delete(id); else next.add(id); return next; })}><ChevronDown size={16} className={open ? '' : styles.chevronClosed} /></button> : <span className={styles.treeSpacer} />}
        <div className={bulk.details}>
          <label className={styles.agentCheckbox}>
            <input type="checkbox" checked={!isProtected && selected.has(id)} disabled={selectionLocked || !selectable(row)}
              aria-describedby={`bulk-instructions-${id}`} onChange={() => toggle(id)} />
            {isProtected && <X className={bulk.protected} aria-hidden="true" size={16} />}
            <span>{row.project.name}</span>
          </label>
          <span className={bulk.path}>{row.project.canonical_path || 'Без папки'}</span>
          <span className={isProtected ? bulk.failure : result?.ok ? bulk.success : result ? bulk.failure : bulk.hint}
            id={`bulk-instructions-${id}`}>{isProtected ? protectedMessage : result?.message ?? row.message}</span>
          {isProtected && result && <span className={result.ok ? bulk.success : bulk.failure}>{result.message}</span>}
        </div>
      </div>{nested && open && <div className={bulk.branch}>{renderRows(id)}</div>}</li>;
    })}</ul>;
  }
  return <Dialog.Root open onOpenChange={next => { if (!next && !busy) onClose(); }}><Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={`${styles.dialog} ${styles.settingsDialog}`} onEscapeKeyDown={event => { if (busy) event.preventDefault(); }} onInteractOutside={event => { if (busy) event.preventDefault(); }}>
    <Dialog.Title className={styles.dialogTitle}>Обновить AGENTS.md в пространствах</Dialog.Title>
    <Dialog.Description className={styles.dialogDescription}>Примените сохранённый общий шаблон к выбранным пространствам. Вложенные пространства выбираются отдельно. Остальной текст файлов сохраняется.</Dialog.Description>
    <button tabIndex={-1} type="button" className={styles.closeButton} disabled={busy} aria-label="Закрыть обновление инструкций" onClick={onClose}><X size={18} /></button>
    <div className={bulk.actions}><button tabIndex={-1} type="button" className={styles.secondary} disabled={selectionLocked || !rows.some(selectable)} onClick={() => { setSelected(new Set(rows.filter(selectable).map(row => row.project.project_id))); setExpanded(new Set(rows.map(row => row.project.project_id))); }}>Выбрать все</button><button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || !selected.size} onClick={() => setSelected(new Set())}>Снять выбор</button><button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || preview.isFetching} onClick={() => void refresh()}>Проверить заново</button></div>
    {preview.isFetching && <p role="status">Проверяем пространства и файлы…</p>}
    {preview.error && <p role="alert" className={styles.error}>{normalizeError(preview.error).message}</p>}
    {preview.data && rows.length === 0 && <p>Подключённых пространств нет.</p>}
    {renderRows(null)}
    {notice && <p role="status" className={styles.notice}>{notice}</p>}
    {retries.length > 0 && <p className={styles.agentHint}>Ответ на предыдущую отправку потерян. Повтор проверит результат той же операции.</p>}
    <div className={styles.dialogActions}>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={busy} onClick={onClose}>Закрыть</button>
      {retries.length > 0 && <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked} onClick={() => void retry()}>Повторить отправку ({retries.length})</button>}
      <button tabIndex={-1} type="button" className={styles.primary} disabled={selectionLocked || !selectedRows.length} onClick={() => void applySelected()}>{busy ? 'Применяем…' : `${clearSelection ? 'Очистить управляемые блоки' : 'Обновить выбранные'} (${selectedRows.length})`}</button>
    </div>
  </Dialog.Content></Dialog.Portal></Dialog.Root>;
}
