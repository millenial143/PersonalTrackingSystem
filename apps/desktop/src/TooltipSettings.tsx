import { useState } from 'react';
import styles from './App.module.css';
import { readTooltipDelay, saveTooltipDelay } from './Tooltip';

export function TooltipSettings({ disabled = false }: { disabled?: boolean }) {
  const [value, setValue] = useState(() => String(readTooltipDelay()));
  const [error, setError] = useState('');
  return <section className={styles.settingsSection} aria-label="Настройки подсказок">
    <h3>Подсказки</h3>
    <label htmlFor="tooltip-delay">Задержка перед показом подсказки, мс</label>
    <input id="tooltip-delay" type="number" min="0" max="5000" step="50" value={value} disabled={disabled}
      onChange={event => {
        const next = event.currentTarget.value;
        setValue(next);
        const parsed = Number(next);
        if (next === '' || !Number.isInteger(parsed) || parsed < 0 || parsed > 5000) { setError('Укажите целое число от 0 до 5000.'); return; }
        setError(saveTooltipDelay(parsed) ? '' : 'Не удалось сохранить настройку на этом устройстве.');
      }} />
    <p className={styles.agentHint}>От 0 до 5000 мс, по умолчанию 500 мс. Допустимое значение сохраняется сразу.</p>
    {error && <p role="alert" className={styles.fieldError}>{error}</p>}
  </section>;
}
