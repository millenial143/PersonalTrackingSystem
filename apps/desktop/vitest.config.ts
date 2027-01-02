import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  resolve: {
    dedupe: ['react', 'react-dom', '@tanstack/react-query', '@testing-library/jest-dom',
      '@testing-library/react', '@testing-library/user-event', '@tauri-apps/api', 'vitest'],
  },
  server: {
    fs: { allow: ['.', '../../tests/desktop/frontend'] },
  },
  test: {
    environment: 'jsdom',
    include: ['../../tests/desktop/frontend/**/*.test.tsx'],
    setupFiles: ['../../tests/desktop/frontend/test-setup.ts'],
    clearMocks: true,
  },
});
