import { createContext } from 'react';
export type SettingsLeaveGuard = (action: () => void) => void;
export const SettingsLeaveContext = createContext<((guard: SettingsLeaveGuard | null) => void) | null>(null);
