import { useContext, useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import * as Dialog from '@radix-ui/react-dialog';
import { FileText, X } from 'lucide-react';
import type { InstructionBook, InstructionInspection, InstructionSettingsV2, InstructionValue } from '../../../packages/contracts';
import { applyInstructions, getInstructions, getInstructionsStatus, normalizeError, previewInstructions, saveInstructions } from './bridge';
import type { InstructionPublishRequest, InstructionSaveRequest } from './bridge';
import styles from './App.module.css';
import modules from './InstructionModules.module.css';
import { BulkInstructionsDialog } from './BulkInstructionsDialog';
import { CopyGlobalInstruction, InstructionModuleEditor } from './InstructionModuleEditor';
import { SettingsLeaveContext } from './settingsLeave';

export const instructionStates: Record<InstructionInspection['status'], string> = {
  missing: 'Инструкции не добавлены', current: 'Инструкции актуальны', outdated: 'Есть новая версия инструкций',
  conflict: 'Файл требует проверки', unavailable: 'Папка недоступна', read_only: 'Файл только для чтения', excluded: 'Обновление недоступно',
};

type Draft = { value: InstructionValue; sourceEtag: string | null };

export function DiscardDialog({ open, onStay, onDiscard }: { open: boolean; onStay: () => void; onDiscard: () => void }) {
  return <Dialog.Root open={open} onOpenChange={next => { if (!next) onStay(); }}><Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={styles.dialog} role="alertdialog">
    <Dialog.Title className={styles.dialogTitle}>Есть несохранённые изменения</Dialog.Title>
    <Dialog.Description className={styles.dialogDescription}>Можно остаться и сохранить изменения или продолжить без сохранения.</Dialog.Description>
    <div className={styles.dialogActions}><button tabIndex={-1} type="button" className={styles.secondary} onClick={onStay}>Остаться</button><button tabIndex={-1} type="button" className={styles.primary} onClick={onDiscard}>Продолжить без сохранения</button></div>
  </Dialog.Content></Dialog.Portal></Dialog.Root>;
}

function InstructionPreview({ book }: { book: InstructionBook }) {
  const [snapshot, setSnapshot] = useState(book);
  useEffect(() => {
    const timer = window.setTimeout(() => setSnapshot(book), 180);
    return () => window.clearTimeout(timer);
  }, [book]);
  const preview = useQuery({ queryKey: ['instructions-preview', snapshot], queryFn: () => previewInstructions(snapshot),
    enabled: snapshot === book, gcTime: 0, staleTime: Infinity, retry: false });
  const pending = snapshot !== book || preview.isPending;
  const error = !pending && (preview.error ? normalizeError(preview.error).message : preview.data?.error);
  return <section aria-label="Предпросмотр инструкций">
    <h4>Предпросмотр инструкций</h4>
    {pending ? <p role="status">Обновляем предпросмотр…</p>
      : error ? <p className={styles.error} role="alert">{error} Отключите или исправьте модуль, чтобы применить шаблон.</p>
      : preview.data?.text === '' ? <p className={styles.agentHint}>Модули не выбраны. Применение очистит управляемый блок. Другие части AGENTS.md сохранятся.</p>
      : <pre className={modules.preview} aria-label="Текст предпросмотра">{preview.data?.text}</pre>}
  </section>;
}

export function InstructionsEditor({ projectId, disabled = false, onDirtyChange, onBusyChange }: {
  projectId?: string; disabled?: boolean; onDirtyChange?: (dirty: boolean) => void; onBusyChange?: (busy: boolean) => void;
}) {
  const client = useQueryClient();
  const key = ['instructions', projectId ?? 'global'];
  const query = useQuery({ queryKey: key, queryFn: () => getInstructions(projectId), refetchInterval: 2000, refetchIntervalInBackground: false });
  const [base, setBase] = useState<InstructionSettingsV2 | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [notice, setNotice] = useState('');
  const [bulkTemplate, setBulkTemplate] = useState<InstructionSettingsV2 | null>(null);
  const attempt = useRef<InstructionSaveRequest | null>(null);
  const dirty = Boolean(base && draft && JSON.stringify(base.value) !== JSON.stringify(draft.value));
  const remoteChanged = Boolean(base && query.data?.etag && query.data.etag !== base.etag);
  const currentGlobal = query.data?.global ?? base?.global;
  const value = draft?.value;
  const inherited = value?.scope === 'project' && value.mode === 'inherit';
  const book = value?.scope === 'global' ? value.book : inherited ? currentGlobal?.book : value?.own;

  function accept(settings: InstructionSettingsV2) {
    setBase(settings);
    setDraft({ value: settings.value, sourceEtag: null });
    attempt.current = null;
  }

  const save = useMutation({
    mutationFn: (request: InstructionSaveRequest) => saveInstructions(request),
    onSuccess: async settings => {
      await client.cancelQueries({ queryKey: key, exact: true });
      client.setQueryData(key, settings);
      accept(settings);
      await Promise.all([
        client.invalidateQueries({ queryKey: ['instructions'] }),
        client.invalidateQueries({ queryKey: ['instructions-status'] }),
      ]);
      setNotice('Шаблон сохранён.');
    },
    onError: cause => { if (!normalizeError(cause).retryable) attempt.current = null; },
  });
  const locked = disabled || save.isPending || Boolean(bulkTemplate);
  useEffect(() => {
    if (query.data && !dirty && !save.isPending && !bulkTemplate && query.data.etag !== base?.etag) accept(query.data);
  }, [query.data, dirty, save.isPending, base?.etag, bulkTemplate]);
  useEffect(() => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);
  useEffect(() => { onBusyChange?.(save.isPending || Boolean(bulkTemplate)); }, [save.isPending, bulkTemplate, onBusyChange]);

  function change(next: InstructionValue, sourceEtag = draft?.sourceEtag ?? null) {
    setDraft({ value: next, sourceEtag });
    setNotice('');
    attempt.current = null;
    save.reset();
  }

  function updateBook(next: InstructionBook) {
    if (value?.scope === 'global') change({ ...value, book: next });
    if (value?.scope === 'project') change({ ...value, own: next });
  }

  function submit() {
    if (!base || !draft || !dirty || locked || (remoteChanged && !attempt.current)) return;
    const request = attempt.current ?? {
      ...(projectId ? { project_id: projectId } : {}),
      value: draft.value, expected_etag: base.etag, request_id: crypto.randomUUID(),
      ...(draft.sourceEtag ? { source_global_etag: draft.sourceEtag } : {}),
    };
    attempt.current = request;
    save.mutate(request);
  }

  async function reload(keepDraft: boolean) {
    const updated = await query.refetch();
    if (updated.error || !updated.data) return;
    if (keepDraft) {
      if (!attempt.current) setBase(updated.data);
    } else accept(updated.data);
    save.reset();
  }

  const error = save.error ?? query.error;
  const showReload = Boolean(error || (dirty && remoteChanged));
  return <section className={styles.instructionsEditor}>
    <h3>{projectId ? 'Модули для этого пространства' : 'Общие инструкции для агентов'}</h3>
    <p className={styles.agentHint}>{projectId ? 'Сохраните настройки и отдельно примените их к AGENTS.md.' : 'Общий шаблон используется в пространствах, которые его наследуют. Сохранение не меняет AGENTS.md.'}</p>
    {query.isPending && <p>Загружаем инструкции…</p>}
    {base && value && <form onSubmit={event => { event.preventDefault(); submit(); }}>
      <fieldset className={modules.fieldset} disabled={locked}>
        {value.scope === 'project' && <>
          <label className={styles.agentCheckbox}>
            <input type="checkbox" checked={inherited} disabled={inherited && !value.own && !currentGlobal}
              onChange={event => {
                if (event.target.checked) change({ ...value, mode: 'inherit' });
                else if (value.own) change({ ...value, mode: 'own' });
                else if (currentGlobal) change({ ...value, mode: 'own', own: currentGlobal.book }, currentGlobal.etag);
              }} />Использовать общий шаблон
          </label>
          <p className={styles.agentHint}>{inherited ? 'При переходе на свой шаблон в пространстве сохранится копия. Если у пространства уже есть своя копия, откроется она.' : 'Свой шаблон — независимая копия. Последующие изменения общего шаблона применяются только к наследующим пространствам.'}</p>
          <label className={styles.agentCheckbox}>
            <input type="checkbox" checked={value.protected} onChange={event => change({ ...value, protected: event.target.checked })} />
            Защитить пространство от общего обновления
          </label>
        </>}
        {book && <InstructionModuleEditor key={inherited ? 'inherit' : 'editable'} book={book} builtins={base.builtins} readOnly={inherited} onChange={updateBook} />}
        {value.scope === 'project' && !inherited && book && currentGlobal && <CopyGlobalInstruction
          global={currentGlobal} book={book} builtins={base.builtins} disabled={locked} sourceEtag={draft?.sourceEtag ?? null}
          onCopy={(module, etag) => change({ ...value, own: { modules: book.modules.some(item => item.id === module.id)
            ? book.modules.map(item => item.id === module.id ? module : item) : [...book.modules, module] } }, etag)} />}
        {book && <InstructionPreview book={book} />}
        {remoteChanged && dirty && <p className={styles.warning}>Шаблон изменился в другом окне. Черновик остался в редакторе.</p>}
        <button tabIndex={-1} type="submit" className={styles.secondary} disabled={!dirty || locked || (remoteChanged && !attempt.current)}>
          {save.isPending ? 'Сохраняем…' : attempt.current ? 'Повторить сохранение' : 'Сохранить шаблон'}
        </button>
      </fieldset>
    </form>}
    {!projectId && <>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={locked || dirty || !base} onClick={() => base && setBulkTemplate(base)}>Обновить в пространствах</button>
      {dirty && <p className={styles.agentHint}>Сначала сохраните общий шаблон, затем обновите его в пространствах.</p>}
      {bulkTemplate && <BulkInstructionsDialog template={bulkTemplate} disabled={disabled} onClose={() => setBulkTemplate(null)} />}
    </>}
    {showReload && <div role={error ? 'alert' : undefined} className={error ? styles.error : undefined}>
      {error && <p>{normalizeError(error).message}</p>}
      <button tabIndex={-1} type="button" className={styles.textButton} disabled={locked} onClick={() => void reload(dirty)}>Перечитать версию, сохранив черновик</button>
      {dirty && !attempt.current && <button tabIndex={-1} type="button" className={styles.textButton} disabled={locked} onClick={() => void reload(false)}>Загрузить настройки без черновика</button>}
    </div>}
    {notice && <p className={styles.notice} role="status">{notice}</p>}
  </section>;
}

function publishLabel(value?: InstructionInspection) {
  if (value?.action === 'clear') return 'Очистить управляемый блок';
  return value?.status === 'outdated' ? 'Обновить инструкции в AGENTS.md' : 'Создать / дополнить AGENTS.md';
}

export function ProjectInstructions({ projectId, projectName, disabled = false, onOpenChange }: {
  projectId: string; projectName: string; disabled?: boolean; onOpenChange?: (open: boolean) => void;
}) {
  const client = useQueryClient();
  const [open, setOpen] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [editorBusy, setEditorBusy] = useState(false);
  const [discard, setDiscard] = useState<{ action: () => void } | null>(null);
  const [notice, setNotice] = useState('');
  const [failedAttempt, setFailedAttempt] = useState<InstructionPublishRequest | null>(null);
  const registerLeave = useContext(SettingsLeaveContext);
  const statusKey = ['instructions-status', projectId];
  const status = useQuery({ queryKey: statusKey, queryFn: () => getInstructionsStatus(projectId), refetchInterval: 2000, refetchIntervalInBackground: false });
  const apply = useMutation({
    mutationFn: (request: InstructionPublishRequest) => applyInstructions(request),
    onSuccess: async () => {
      setFailedAttempt(null);
      await client.invalidateQueries({ queryKey: statusKey });
      setNotice('Управляемый блок AGENTS.md проверен и обновлён.');
    },
    onError: (cause, request) => setFailedAttempt(normalizeError(cause).retryable ? request : null),
  });
  const busy = editorBusy || apply.isPending;
  function show(next: boolean) { setOpen(next); setNotice(''); apply.reset(); }
  function close(next: boolean) {
    if (busy) return;
    if (!next && dirty) setDiscard({ action: () => show(false) });
    else show(next);
  }
  useEffect(() => {
    if (!open) return;
    onOpenChange?.(true);
    return () => onOpenChange?.(false);
  }, [open, onOpenChange]);
  useEffect(() => {
    if (!open || !registerLeave) return;
    registerLeave(action => {
      if (busy) return;
      if (dirty) setDiscard({ action: () => { show(false); action(); } }); else action();
    });
    return () => registerLeave(null);
  }, [open, registerLeave, busy, dirty]);

  const inspection = status.data;
  const state = inspection?.status;
  const publishLocked = disabled || busy || dirty;
  function publish() {
    if (publishLocked) return;
    if (failedAttempt) {
      setNotice('');
      apply.mutate(failedAttempt);
    } else if (inspection?.ticket && inspection.action !== 'none') {
      setNotice('');
      apply.mutate({ ticket: inspection.ticket, request_id: crypto.randomUUID() });
    }
  }
  return <>
    <div className={styles.projectInstructions}><button tabIndex={-1} type="button" className={styles.textButton} disabled={disabled} onClick={() => show(true)}><FileText size={16} />AGENTS.md</button><span>{state ? instructionStates[state] : status.error ? 'Не удалось проверить AGENTS.md' : 'Проверяем AGENTS.md…'}</span></div>
    <Dialog.Root open={open} onOpenChange={close}><Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={`${styles.dialog} ${styles.settingsDialog}`}>
      <Dialog.Title className={styles.dialogTitle}>Инструкции агента · {projectName}</Dialog.Title>
      <Dialog.Description className={styles.dialogDescription}>Настройте модули инструкций для пространства. Применение затрагивает только управляемый блок AGENTS.md.</Dialog.Description>
      <button tabIndex={-1} type="button" className={styles.closeButton} aria-label="Закрыть инструкции пространства" disabled={busy} onClick={() => close(false)}><X size={18} /></button>
      <InstructionsEditor projectId={projectId} disabled={disabled || apply.isPending} onDirtyChange={setDirty} onBusyChange={setEditorBusy} />
      <section className={styles.settingsSection}><h3>Файл AGENTS.md</h3><p>{state ? instructionStates[state] : 'Проверяем состояние…'}</p><p className={styles.agentHint}>{inspection?.message}</p><code className={styles.databasePath}>{inspection?.path}</code>
        {dirty && <p className={styles.agentHint}>Сначала сохраните шаблон, затем примените его.</p>}
        <button tabIndex={-1} type="button" className={styles.primary} disabled={publishLocked || (!failedAttempt && (!inspection?.ticket || inspection.action === 'none' || Boolean(status.error) || Boolean(apply.error)))}
          onClick={publish}>{apply.isPending ? 'Применяем…' : failedAttempt ? 'Повторить отправку' : publishLabel(inspection)}</button>
        {(apply.error ?? status.error) && <div role="alert" className={styles.error}><p>{normalizeError(apply.error ?? status.error).message}</p><button tabIndex={-1} type="button" className={styles.textButton}
          disabled={busy || disabled} onClick={async () => { const updated = await status.refetch(); if (!updated.error && !failedAttempt) apply.reset(); }}>Проверить файл заново</button></div>}
        {notice && <p className={styles.notice} role="status">{notice}</p>}
      </section>
    </Dialog.Content></Dialog.Portal></Dialog.Root>
    <DiscardDialog open={Boolean(discard)} onStay={() => setDiscard(null)} onDiscard={() => { const action = discard?.action; setDiscard(null); setDirty(false); action?.(); }} />
  </>;
}
