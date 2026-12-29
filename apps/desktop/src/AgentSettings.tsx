import { useRef, useState } from 'react';
import type { FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import * as Dialog from '@radix-ui/react-dialog';
import { Copy, Plus, X } from 'lucide-react';
import { agentConfiguration, createAgentProfile, listAgentProfiles, normalizeError, revokeAgentProfile, testAgentService, updateAgentProfile } from './bridge';
import type { AccessCreate, AccessList, AccessUpdate, ProfileView, ProjectView } from '../../../packages/contracts';
import styles from './App.module.css';
import { AfishaBanner } from './AfishaBanner';

type Draft = { name: string; project_ids: string[]; auto_add_projects: boolean; write: boolean; project_context: boolean; enabled: boolean };
const emptyDraft = (): Draft => ({ name: '', project_ids: [], auto_add_projects: false, write: false, project_context: false, enabled: true });
const fromView = (view: ProfileView): Draft => ({ name: view.profile.name, project_ids: [...view.profile.project_ids], auto_add_projects: view.profile.auto_add_projects ?? false, write: view.profile.write, project_context: view.profile.project_context, enabled: view.profile.enabled });
function timestamp(value: string | null) { return value ? new Date(value).toLocaleString() : 'Ещё не было'; }

export function AgentSettings({ projects, onBusyChange }: { projects: ProjectView[]; onBusyChange?: (busy: boolean) => void }) {
  const queryClient = useQueryClient();
  const profiles = useQuery({ queryKey: ['agent-profiles'], queryFn: listAgentProfiles, refetchInterval: 2000, refetchIntervalInBackground: false });
  const [editing, setEditing] = useState<ProfileView | null>(null);
  const [draft, setDraft] = useState<Draft>(emptyDraft);
  const [notice, setNotice] = useState('');
  const requests = useRef(new Map<string, string>());
  const selected = profiles.data?.profiles.find(view => view.profile.id === editing?.profile.id);
  const configuration = useQuery({ queryKey: ['agent-config', editing?.profile.id], queryFn: () => agentConfiguration(editing!.profile.id), enabled: Boolean(editing), staleTime: Infinity });
  function requestId(key: string) { const id = requests.current.get(key) ?? crypto.randomUUID(); requests.current.set(key, id); return id; }
  function remember(view: ProfileView) {
    queryClient.setQueryData<AccessList>(['agent-profiles'], old => ({ profiles: [...(old?.profiles ?? []).filter(item => item.profile.id !== view.profile.id), view] }));
    setEditing(view); setDraft(fromView(view));
    void queryClient.invalidateQueries({ queryKey: ['agent-profiles'] });
  }
  const save = useMutation({
    mutationFn: async () => {
      const settings = { ...draft, name: draft.name.trim(), project_ids: [...draft.project_ids].sort() };
      if (editing) {
        const params: Omit<AccessUpdate, 'request_id'> = { ...settings, profile_id: editing.profile.id, expected_etag: editing.etag };
        const key = `update:${JSON.stringify(params)}`;
        const view = await updateAgentProfile({ ...params, request_id: requestId(key) }); requests.current.delete(key); return view;
      }
      const { enabled: _enabled, ...params } = settings;
      const key = `create:${JSON.stringify(params)}`;
      const input: AccessCreate = { ...params, request_id: requestId(key) };
      const view = await createAgentProfile(input); requests.current.delete(key); return view;
    },
    onMutate: () => { onBusyChange?.(true); setNotice(''); },
    onSuccess: view => { remember(view); setNotice('Настройки доступа сохранены.'); },
    onSettled: () => onBusyChange?.(false),
  });
  const revoke = useMutation({
    mutationFn: async (view: ProfileView) => {
      const params = { profile_id: view.profile.id, expected_etag: view.etag };
      const key = `revoke:${JSON.stringify(params)}`;
      const result = await revokeAgentProfile({ ...params, request_id: requestId(key) }); requests.current.delete(key); return result;
    },
    onMutate: () => { onBusyChange?.(true); setNotice(''); },
    onSuccess: view => { remember(view); setNotice('Доступ отключён. Новые запросы этого профиля запрещены.'); },
    onSettled: () => onBusyChange?.(false),
  });
  const check = useMutation({ mutationFn: testAgentService, onSuccess: result => setNotice(`Локальная служба ${result.service_version} доступна. Подключение внешнего агента этой проверкой не проверяется.`) });
  const busy = save.isPending || revoke.isPending;
  function select(view: ProfileView | null) { setEditing(view); setDraft(view ? fromView(view) : emptyDraft()); setNotice(''); save.reset(); revoke.reset(); check.reset(); }
  async function reloadSettings() {
    const result = await profiles.refetch();
    const current = result.data?.profiles.find(view => view.profile.id === editing?.profile.id);
    if (current) select(current);
  }
  function submit(event: FormEvent) { event.preventDefault(); if (draft.name.trim() && !busy) save.mutate(); }
  async function copy() {
    if (!configuration.data) return;
    try { await navigator.clipboard.writeText(configuration.data); setNotice('Конфигурация скопирована. Вставьте её в настройки MCP вашего агента.'); }
    catch { setNotice('Не удалось скопировать автоматически. Выделите конфигурацию и скопируйте её вручную.'); }
  }
  const error = save.error ?? revoke.error ?? check.error ?? profiles.error;
  const detail = error ? normalizeError(error) : null;
  const missingIds = draft.project_ids.filter(id => !projects.some(project => project.project_id === id));
  return <div>
    <Dialog.Title className={styles.dialogTitle}>Настройки · Агент</Dialog.Title>
    <AfishaBanner inSettings />
    <Dialog.Description className={styles.dialogDescription}>Подключите внешнего агента через MCP. Для каждого профиля выберите пространства и права доступа.</Dialog.Description>
    <div className={styles.agentLayout}>
      <nav className={styles.agentProfiles} aria-label="Профили агента">
        <button tabIndex={-1} type="button" className={`${styles.projectButton} ${!editing ? styles.selected : ''}`} disabled={busy} onClick={() => select(null)}><Plus size={16} />Новый профиль</button>
        {profiles.data?.profiles.map(view => <button tabIndex={-1} type="button" key={view.profile.id} disabled={busy} onClick={() => select(view)} className={`${styles.projectButton} ${editing?.profile.id === view.profile.id ? styles.selected : ''}`} aria-pressed={editing?.profile.id === view.profile.id}>
          <span>{view.profile.name}</span><small>{view.profile.enabled ? (view.profile.write ? 'Изменение' : 'Чтение') : 'Отключён'}</small>
        </button>)}
        {profiles.isPending && <p className={styles.loading}>Загружаем профили…</p>}
      </nav>
      <div className={styles.agentDetail}>
        <form onSubmit={submit} aria-label="Доступ агента">
          <label htmlFor="agent-profile-name">Название профиля</label>
          <input id="agent-profile-name" className={styles.agentInput} value={draft.name} disabled={busy} onChange={event => setDraft(value => ({ ...value, name: event.target.value }))} placeholder="Например, помощник по пространству" />
          <fieldset disabled={busy} className={styles.agentFieldset}>
            <legend>Доступные пространства</legend>
            <label className={styles.agentCheckbox}><input type="checkbox" checked={draft.auto_add_projects} onChange={event => setDraft(value => ({ ...value, auto_add_projects: event.target.checked }))} /><span>Автоматически разрешать новые пространства</span></label>
            <p className={styles.agentHint}>{draft.auto_add_projects
              ? 'После сохранения новые подключённые пространства будут получать права этого профиля, пока доступ включён. Уже подключённые пространства и «Личное» выбираются вручную.'
              : '«Личное» и новые пространства нужно выбирать вручную.'} Отключение этой настройки сохраняет уже выданные разрешения.</p>
            <div className={styles.agentProjects}>{projects.map(project => <label key={project.project_id} className={styles.agentCheckbox}>
              <input type="checkbox" checked={draft.project_ids.includes(project.project_id)} onChange={event => setDraft(value => ({ ...value, project_ids: event.target.checked ? [...value.project_ids, project.project_id] : value.project_ids.filter(id => id !== project.project_id) }))} />
              <span>{project.name}</span>
            </label>)}
            {missingIds.map(id => <label key={id} className={styles.agentCheckbox}><input type="checkbox" checked onChange={() => setDraft(value => ({ ...value, project_ids: value.project_ids.filter(item => item !== id) }))} /><span>Недоступное пространство ({id})</span></label>)}</div>
            {draft.project_ids.length === 0 && <p className={styles.agentHint}>Пока ни одно пространство не разрешено.</p>}
          </fieldset>
          <fieldset disabled={busy} className={styles.agentFieldset}>
            <legend>Права</legend>
            <label className={styles.agentCheckbox}><input type="checkbox" checked={draft.write} onChange={event => setDraft(value => ({ ...value, write: event.target.checked }))} /><span>Создавать и изменять задачи</span></label>
            <p className={styles.agentHint}>Без этого разрешения агент может только читать задачи.</p>
            <label className={styles.agentCheckbox}><input type="checkbox" checked={draft.project_context} onChange={event => setDraft(value => ({ ...value, project_context: event.target.checked }))} /><span>Передавать пути пространств и прикреплённых файлов</span></label>
            {editing && <label className={styles.agentCheckbox}><input type="checkbox" checked={draft.enabled} onChange={event => setDraft(value => ({ ...value, enabled: event.target.checked }))} /><span>Доступ включён</span></label>}
          </fieldset>
          <div className={styles.agentActions}><button tabIndex={-1} type="submit" className={styles.primary} disabled={busy || !draft.name.trim()}>{save.isPending ? 'Сохраняем…' : editing ? 'Сохранить доступ' : 'Создать профиль'}</button>
            {selected?.profile.enabled && <button tabIndex={-1} type="button" className={styles.secondary} disabled={busy} onClick={() => revoke.mutate(selected)}>Отключить доступ сейчас</button>}
          </div>
        </form>
        {detail && <div className={styles.error} role="alert"><p>{detail.message}</p>{Object.values(detail.field_errors).map(message => <p key={message}>{message}</p>)}{detail.code === 'CONFLICT' && selected && <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => void reloadSettings()}>Загрузить текущие настройки</button>}{profiles.error && <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => void profiles.refetch()}>Повторить загрузку</button>}</div>}
        {selected && <>
          <dl className={styles.agentActivity}><div><dt>Последний запрос</dt><dd>{timestamp(selected.last_used_at)}</dd></div><div><dt>Последняя ошибка</dt><dd>{selected.last_error ?? 'Нет'}</dd></div></dl>
          <section className={styles.agentConfig} aria-label="Подключение MCP">
            <h3>Подключение MCP</h3><p className={styles.agentHint}>Добавьте эту конфигурацию в настройки внешнего агента. Секрет доступа хранится локально и не входит в конфигурацию.</p>
            {!selected.profile.enabled && <p className={styles.warning}>Доступ отключён. Включите его и сохраните настройки, чтобы агент мог работать.</p>}
            {configuration.data && <><textarea aria-label="Конфигурация MCP" readOnly value={configuration.data} spellCheck={false} /><button tabIndex={-1} type="button" className={styles.secondary} onClick={() => void copy()}><Copy size={14} />Скопировать конфигурацию</button></>}
            {configuration.isPending && <p className={styles.loading}>Готовим конфигурацию…</p>}
            {configuration.error && <p role="alert" className={styles.fieldError}>{normalizeError(configuration.error).message}</p>}
          </section>
        </>}
        <div className={styles.agentService}><button tabIndex={-1} type="button" className={styles.secondary} disabled={check.isPending} onClick={() => { setNotice(''); check.mutate(); }}>{check.isPending ? 'Проверяем…' : 'Проверить локальную службу'}</button><p className={styles.agentHint}>Эта проверка не подключает внешний MCP-клиент.</p></div>
        <p className={styles.notice} role="status" aria-live="polite">{notice || ' '}</p>
      </div>
    </div>
  </div>;
}

export function AgentSettingsDialog({ open, onOpenChange, projects }: { open: boolean; onOpenChange: (value: boolean) => void; projects: ProjectView[] }) {
  const [busy, setBusy] = useState(false);
  return <Dialog.Root open={open} onOpenChange={next => { if (!busy) onOpenChange(next); }}><Dialog.Portal><Dialog.Overlay className={styles.overlay} /><Dialog.Content className={`${styles.dialog} ${styles.agentDialog}`}>
    <Dialog.Close asChild><button tabIndex={-1} type="button" className={styles.closeButton} aria-label="Закрыть настройки агента" disabled={busy}><X size={18} /></button></Dialog.Close>
    <AgentSettings projects={projects} onBusyChange={setBusy} />
  </Dialog.Content></Dialog.Portal></Dialog.Root>;
}
