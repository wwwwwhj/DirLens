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
          // 只对首屏共享依赖分组，避免把按需加载页面的 Table 拉回入口。
          {name: 'react', test: /[/\\]node_modules[/\\](?:react|react-dom|scheduler|@tanstack)[/\\]/, priority: 10},
          {name: 'controls', test: /[/\\]antd[/\\]es[/\\](?:select|modal)[/\\]/},
        ]},
      },
    },
  },
});
