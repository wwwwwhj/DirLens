import {defineConfig} from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  server: {port: 1420, strictPort: true},
  build: {
    rolldownOptions: {
      output: {
        // Shared Ant Design utilities must initialize before their consumers across chunks.
        strictExecutionOrder: true,
        codeSplitting: {groups: [
          {name: 'vendor', test: /[/\\]node_modules[/\\]/, minSize: 100_000, maxSize: 800_000},
        ]},
      },
    },
  },
});
