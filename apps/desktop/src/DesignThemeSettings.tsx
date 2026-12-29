import { useEffect, useState } from 'react';
import { designThemes, isDesignTheme, readDesignTheme, saveDesignTheme } from './appearance';
import styles from './App.module.css';

export function DesignThemeSettings({ disabled }: { disabled: boolean }) {
  const [theme, setTheme] = useState(readDesignTheme);
  const [error, setError] = useState(false);
  useEffect(() => {
    const refresh = () => setTheme(readDesignTheme());
    window.addEventListener('storage', refresh);
    return () => window.removeEventListener('storage', refresh);
  }, []);
  return <section className={styles.settingsSection} aria-label="Оформление">
    <h3>Оформление</h3>
    <label htmlFor="design-theme">Тема</label>
    <select id="design-theme" className={styles.agentInput} disabled={disabled} value={theme} onChange={event => {
      const next = event.target.value;
      if (!isDesignTheme(next)) return;
      try {
        saveDesignTheme(next);
        setTheme(next);
        setError(false);
      } catch { setError(true); }
    }}>
      {Object.entries(designThemes).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
    </select>
    {error && <p role="alert" className={styles.fieldError}>Не удалось сохранить тему на этом устройстве.</p>}
  </section>;
}
