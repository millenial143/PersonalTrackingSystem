import { useId, useState } from 'react';
import type { BuiltinInstruction, InstructionBook, InstructionModule } from '../../../packages/contracts';
import styles from './App.module.css';
import modules from './InstructionModules.module.css';

export function moduleTitle(module: InstructionModule, builtins: BuiltinInstruction[]) {
  if (module.kind === 'builtin') return builtins.find(item => item.id === module.id)?.title ?? module.id;
  return module.kind === 'legacy' ? 'Сохранённый текст' : module.title.trim() || 'Новый модуль';
}

const maxModules = 64;

export function InstructionModuleEditor({ book, builtins, readOnly, onChange }: {
  book: InstructionBook;
  builtins: BuiltinInstruction[];
  readOnly: boolean;
  onChange: (book: InstructionBook) => void;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  const prefix = useId();
  function replace(id: string, next: InstructionModule) {
    onChange({ modules: book.modules.map(module => module.id === id ? next : module) });
  }
  function edit(module: InstructionModule) {
    if (module.kind === 'custom') { setEditing(module.id); return; }
    if (module.kind === 'legacy') {
      const editable = { ...module, kind: 'custom' as const, id: crypto.randomUUID(), title: moduleTitle(module, builtins) };
      replace(module.id, editable);
      setEditing(editable.id);
    }
  }
  function add(source?: InstructionModule) {
    if (book.modules.length >= maxModules) return;
    const template = source?.kind === 'builtin' ? builtins.find(item => item.id === source.id) : source;
    const copy: InstructionModule = {
      kind: 'custom', id: crypto.randomUUID(), enabled: !source,
      title: source ? Array.from(`Копия: ${moduleTitle(source, builtins)}`).slice(0, 120).join('') : '',
      text: template && 'text' in template ? template.text : '',
    };
    onChange({ modules: [...book.modules, copy] });
    setEditing(copy.id);
  }
  return <div className={modules.book}>
    <ul className={modules.list} aria-label="Модули инструкций">{book.modules.map(module => {
      const title = moduleTitle(module, builtins);
      const id = `${prefix}-${module.id}`;
      return <li className={modules.module} key={module.id}>
        <div className={modules.row}>
          <label className={styles.agentCheckbox}>
            <input type="checkbox" checked={module.enabled} disabled={readOnly} onChange={event => replace(module.id, { ...module, enabled: event.target.checked })} />
            <span>{title}</span>
          </label>
          {!readOnly && <div className={modules.actions}>
            {module.kind === 'builtin' && <button tabIndex={-1} type="button" className={styles.textButton} disabled={book.modules.length >= maxModules} onClick={() => add(module)}>Копировать «{title}»</button>}
            {module.kind === 'custom' && editing !== module.id && <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => edit(module)}>Редактировать «{title}»</button>}
            {module.kind === 'legacy' && <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => edit(module)}>Заменить редактируемым модулем</button>}
            {module.kind !== 'builtin' && <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => setDeleting(module.id)}>Удалить «{title}»</button>}
          </div>}
        </div>
        {!readOnly && deleting === module.id && <div className={modules.confirm} role="group" aria-label={`Удаление модуля «${title}»`}>
          <p>Удалить модуль из этого шаблона?</p>
          <div className={modules.actions}>
            <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => setDeleting(null)}>Отмена</button>
            <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => {
              onChange({ modules: book.modules.filter(item => item.id !== module.id) });
              setDeleting(null);
              if (editing === module.id) setEditing(null);
            }}>Удалить модуль</button>
          </div>
        </div>}
        {!readOnly && module.kind === 'custom' && editing === module.id && <div className={modules.fields}>
          <label htmlFor={`${id}-title`}>Название модуля</label>
          <input autoFocus id={`${id}-title`} className={styles.agentInput} value={module.title} onChange={event => replace(module.id, { ...module, title: event.target.value })} />
          <label htmlFor={`${id}-text`}>Текст модуля</label>
          <textarea id={`${id}-text`} className={styles.agentInput} rows={5} value={module.text} onChange={event => replace(module.id, { ...module, text: event.target.value })} />
          <button tabIndex={-1} type="button" className={styles.textButton} onClick={() => setEditing(null)}>Готово</button>
        </div>}
      </li>;
    })}</ul>
    {!readOnly && <button tabIndex={-1} type="button" className={styles.secondary} disabled={book.modules.length >= maxModules} onClick={() => add()}>Добавить модуль</button>}
  </div>;
}

export function CopyGlobalInstruction({ global, book, builtins, disabled, sourceEtag, onCopy }: {
  global: { book: InstructionBook; etag: string };
  book: InstructionBook;
  builtins: BuiltinInstruction[];
  disabled: boolean;
  sourceEtag: string | null;
  onCopy: (module: InstructionModule, etag: string) => void;
}) {
  const id = useId();
  const [selected, setSelected] = useState('');
  const [replacement, setReplacement] = useState<{ module: InstructionModule; etag: string } | null>(null);
  const module = global.book.modules.find(item => item.id === selected);
  const sourceChanged = sourceEtag !== null && sourceEtag !== global.etag;
  const duplicate = module && book.modules.some(item => item.id === module.id);
  const atLimit = book.modules.length >= maxModules && !duplicate;
  return <div className={modules.import}>
    <label htmlFor={id}>Модуль общего шаблона</label>
    <div className={modules.actions}>
      <select id={id} className={styles.agentInput} value={module?.id ?? ''} disabled={disabled || sourceChanged}
        onChange={event => { setSelected(event.target.value); setReplacement(null); }}>
        <option value="">Выберите модуль</option>
        {global.book.modules.map(item => <option key={item.id} value={item.id}>{moduleTitle(item, builtins)}</option>)}
      </select>
      <button tabIndex={-1} type="button" className={styles.secondary} disabled={!module || atLimit || disabled || sourceChanged} onClick={() => {
        if (!module) return;
        if (duplicate) setReplacement({ module, etag: global.etag });
        else onCopy(module, global.etag);
      }}>Копировать из общих</button>
    </div>
    {sourceChanged && <p className={styles.warning}>Общий шаблон изменился после копирования. Перед новой попыткой проверьте актуальные настройки.</p>}
    {replacement && <div className={modules.confirm} role="group" aria-label="Замена модуля">
      <p>В пространстве уже есть модуль «{moduleTitle(replacement.module, builtins)}» с этим идентификатором.</p>
      <div className={modules.actions}>
        <button tabIndex={-1} type="button" className={styles.secondary} onClick={() => setReplacement(null)}>Отмена</button>
        <button tabIndex={-1} type="button" className={styles.secondary} disabled={disabled || replacement.etag !== global.etag || sourceChanged}
          onClick={() => { onCopy(replacement.module, replacement.etag); setReplacement(null); }}>Заменить копией</button>
      </div>
    </div>}
  </div>;
}
