import { useRef, useState, type KeyboardEvent } from 'react';
import { Check } from 'lucide-react';
import { CardPopover } from './CardPopover';
import styles from './CardPopover.module.css';

type Search = { label: string; placeholder: string };

type Choice = { value: string; label: string; search?: string };

export function CardChoice({ id, label, value, disabled, options, search, descriptionId, onChange }: {
  id: string;
  label: string;
  value: string;
  disabled?: boolean;
  options: Choice[];
  search?: Search;
  descriptionId?: string;
  onChange: (value: string) => void;
}) {
  return <CardPopover id={id} label={label} value={options.find(option => option.value === value)?.label ?? ''}
    disabled={disabled} descriptionId={descriptionId}>
    {close => <ChoiceList value={value} options={options} searchField={search} onSelect={option => {
      onChange(option.value);
      close();
    }} />}
  </CardPopover>;
}

function ChoiceList({ value, options, searchField, onSelect }: {
  value: string;
  options: Choice[];
  searchField?: Search;
  onSelect: (option: Choice) => void;
}) {
  const [query, setQuery] = useState('');
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const term = query.trim().replace(/^№\s*/, '').toLocaleLowerCase('ru-RU');
  const matches = term
    ? options.filter(option => `${option.label} ${option.search ?? ''}`.toLocaleLowerCase('ru-RU').includes(term))
    : options;
  const clear = term && options.find(option => option.value === '');
  const results = clear && !matches.includes(clear) ? [clear, ...matches] : matches;
  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === 'Enter' && event.target === search.current && !event.nativeEvent.isComposing &&
      !event.ctrlKey && !event.metaKey && matches[0]) {
      event.preventDefault();
      event.stopPropagation();
      onSelect(matches[0]);
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const items = Array.from(list.current?.querySelectorAll('button') ?? []);
    if (!items.length) return;
    event.preventDefault();
    event.stopPropagation();
    const current = items.indexOf(document.activeElement as HTMLButtonElement);
    if (current === 0 && event.key === 'ArrowUp' && search.current) {
      search.current.focus();
      return;
    }
    const next = event.key === 'ArrowDown' ? (current + 1) % items.length : current <= 0 ? items.length - 1 : current - 1;
    items[next].focus();
  }

  return <div onKeyDown={navigate}>
    {searchField && <input ref={search} className={styles.search} type="search" aria-label={searchField.label}
      placeholder={searchField.placeholder} data-popover-autofocus value={query} onChange={event => setQuery(event.target.value)} />}
    <div ref={list} className={styles.options} role="listbox" aria-label="Варианты">
      {results.map(option => <button key={option.value} type="button" tabIndex={-1} role="option"
        className={styles.option} aria-selected={option.value === value}
        data-popover-autofocus={!searchField && option.value === value ? '' : undefined}
        onClick={() => onSelect(option)}
        onKeyDown={event => {
          if (event.key !== 'Enter' || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
          event.preventDefault();
          event.stopPropagation();
          onSelect(option);
        }}>
        <span>{option.label}</span>{option.value === value && <Check size={15} aria-hidden="true" />}
      </button>)}
    </div>
    {!matches.length && <p className={styles.empty} role="status">Ничего не найдено</p>}
  </div>;
}
