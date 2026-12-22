import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

// The dev server and build both run under Bun. Keep Markdown out of the browser bundle.
declare const Bun: {
  file(url: URL): { text(): Promise<string> };
  markdown: {
    html(source: string, options: { headings: { ids: true }; noHtmlBlocks: true; noHtmlSpans: true }): string;
  };
};

const guide = new URL('./docs/guide.md', import.meta.url);

const documentation: Plugin = {
  name: 'yap-guide',
  transformIndexHtml: {
    order: 'pre',
    async handler(html) {
      if (!html.includes('<!-- guide -->')) return html;
      const contents: string[] = [];
      const article = Bun.markdown.html(await Bun.file(guide).text(), {
        headings: { ids: true },
        noHtmlBlocks: true,
        noHtmlSpans: true,
      }).replace(/<h2 id="([^"]+)">(.+?)<\/h2>/g, (_, id, title) => {
        contents.push(`<li><a href="#${id}">${title.replace(/<[^>]+>/g, '')}</a></li>`);
        return `<h2 id="${id}" tabindex="-1">${title}</h2>`;
      });
      if (!contents.length) throw new Error('No guide sections found in docs/guide.md');
      return html.replace('<!-- contents -->', () => contents.join('\n')).replace('<!-- guide -->', () => article);
    },
  },
  handleHotUpdate({ file, server }) {
    if (!file.replaceAll('\\', '/').endsWith('/docs/guide.md')) return;
    server.ws.send({ type: 'full-reload', path: '/docs/index.html' });
    return [];
  },
};

export default defineConfig({
  plugins: [tailwindcss(), react(), documentation],
  build: {
    target: 'es2022',
    cssMinify: true,
    rolldownOptions: { input: ['index.html', 'docs/index.html'] },
  },
  // Let the dev/preview server answer on the Tailscale hostname (tailscale serve proxies to localhost).
  // Listen on IPv4 loopback: Vite's default on Windows is IPv6-only, which `tailscale serve` can't reach.
  server: { host: '127.0.0.1', allowedHosts: ['.ts.net'] },
  preview: { host: '127.0.0.1', allowedHosts: ['.ts.net'] },
});
