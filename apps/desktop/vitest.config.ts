import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  test: {
    environment: 'jsdom',
    include: ['tests/desktop/frontend/**/*.test.tsx'],
    setupFiles: ['tests/desktop/frontend/test-setup.ts'],
    clearMocks: true,
  },
});
