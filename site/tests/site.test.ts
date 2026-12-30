import { describe, expect, test } from 'bun:test';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { DOWNLOAD_URL, GITHUB_URL, SPECS, VERSION } from '../src/lib/content';
import { pickRelease, stageOf } from '../src/lib/release';

const SITE_DIR = resolve(import.meta.dir, '..');

function walkFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) results.push(...walkFiles(full));
    else results.push(full);
  }
  return results;
}

describe('release fallback and selection', () => {
  test('fallback pins verified v1.10.0 release asset', () => {
    expect(VERSION).toBe('1.10a');
    expect(DOWNLOAD_URL).toBe(
      `${GITHUB_URL}/releases/download/v1.10.0/yap-setup-1.10.0-x64-unsigned.exe`,
    );
    expect(SPECS.find(([k]) => k === 'Version')?.[1]).toBe('1.10a');
  });

  test('pickRelease skips drafts, ignores foreign URLs, and selects newest installer', () => {
    const picked = pickRelease([
      {
        draft: true,
        tag_name: 'v1.9.1',
        assets: [
          {
            name: 'yap-setup-1.9.1-x64-unsigned.exe',
            browser_download_url: `${GITHUB_URL}/releases/download/v1.9.1/yap-setup-1.9.1-x64-unsigned.exe`,
          },
        ],
      },
      {
        draft: false,
        tag_name: 'v1.5.1-a',
        assets: [
          {
            name: 'yap-setup-1.5.1-a-x64-unsigned.exe',
            browser_download_url: 'https://example.com/evil.exe',
          },
        ],
      },
      {
        draft: false,
        tag_name: 'v1.5.0-a',
        assets: [
          {
            name: 'SHA256SUMS.txt',
            browser_download_url: `${GITHUB_URL}/releases/download/v1.5.0-a/SHA256SUMS.txt`,
          },
          {
            name: 'yap-setup-1.5.0-a-x64-unsigned.exe',
            browser_download_url: `${GITHUB_URL}/releases/download/v1.5.0-a/yap-setup-1.5.0-a-x64-unsigned.exe`,
          },
        ],
      },
    ]);

    expect(picked).toEqual({
      version: '1.5.0-a',
      url: `${GITHUB_URL}/releases/download/v1.5.0-a/yap-setup-1.5.0-a-x64-unsigned.exe`,
    });
  });

  test('pickRelease shows the version in the release title', () => {
    const url = `${GITHUB_URL}/releases/download/v1.10.0/yap-setup-1.10.0-x64-unsigned.exe`;
    const release = {
      draft: false,
      tag_name: 'v1.10.0',
      assets: [{ name: 'yap-setup-1.10.0-x64-unsigned.exe', browser_download_url: url }],
    };
    expect(pickRelease([{ ...release, name: 'yap 1.10a' }])).toEqual({ version: '1.10a', url });
    expect(pickRelease([{ ...release, name: null }])).toEqual({ version: '1.10.0', url });
    expect(stageOf('1.10a')).toBeUndefined();
  });

  test('pickRelease offers the highest finished release, whatever came out last', () => {
    const release = (version: string, prerelease: boolean) => ({
      draft: false,
      prerelease,
      tag_name: `v${version}`,
      assets: [
        {
          name: `yap-setup-${version}-x64-unsigned.exe`,
          browser_download_url: `${GITHUB_URL}/releases/download/v${version}/yap-setup-${version}-x64-unsigned.exe`,
        },
      ],
    });
    const older = [release('1.9.1', false), release('1.10.0', false), release('1.9.2', false)];
    expect(pickRelease([release('1.11.0-a', true), release('1.9.5-a', true), ...older])?.version).toBe('1.10.0');
    // Marked wrong on GitHub, its number still says what it is.
    expect(pickRelease([release('1.11.0-a', false), ...older])?.version).toBe('1.10.0');
    // Nothing finished yet: the highest there is.
    expect(pickRelease([release('1.0.0-alpha.2', true), release('1.0.0-alpha.10', true)])?.version).toBe(
      '1.0.0-alpha.10',
    );
  });

  test('stageOf maps alpha/beta tags and omits stable releases', () => {
    expect(stageOf('1.5.0-a')).toBe('alpha');
    expect(stageOf('1.0.0-alpha.4')).toBe('alpha');
    expect(stageOf('2.0.0-b')).toBe('beta');
    expect(stageOf('1.5.0')).toBeUndefined();
  });
});

describe('docs, theme, and visual constraints', () => {
  test('guide markdown produces expected section anchors linked from homepage', () => {
    const md = readFileSync(join(SITE_DIR, 'docs/guide.md'), 'utf8');
    const html = Bun.markdown.html(md, {
      headings: { ids: true },
      noHtmlBlocks: true,
      noHtmlSpans: true,
    });
    const ids = Array.from(html.matchAll(/<h2 id="([^"]+)">/g), (m) => m[1]);
    expect(ids).toContain('install-and-update');
    expect(ids).toContain('soundboard');
    expect(ids).toContain('app-audio');
    expect(ids).toContain('troubleshooting');
  });

  test('no em dashes in site source or docs', () => {
    const files = [
      ...walkFiles(join(SITE_DIR, 'src')),
      ...walkFiles(join(SITE_DIR, 'docs')),
      join(SITE_DIR, 'index.html'),
    ];
    for (const file of files) {
      const content = readFileSync(file, 'utf8');
      expect(content.includes('—'), `Unexpected em dash in ${file}`).toBe(false);
    }
  });

  test('styles use system UI font and docs styles', () => {
    const css = readFileSync(join(SITE_DIR, 'src/styles.css'), 'utf8');
    expect(css).not.toContain('@fontsource-variable/inter');
    expect(css).toContain('--font-sans: system-ui');
    expect(css).toContain('.docs-toc');
    expect(css).toContain('.docs-content');
  });

  test('theme init script and theme hook share key and dark theme-color', () => {
    const initJs = readFileSync(join(SITE_DIR, 'public/theme-init.js'), 'utf8');
    const themeTs = readFileSync(join(SITE_DIR, 'src/lib/theme.ts'), 'utf8');
    expect(initJs).toContain('yap-theme');
    expect(initJs).toContain('#0a0a0a');
    expect(initJs).toContain('#f7f7f2');
    expect(themeTs).toContain("KEY = 'yap-theme'");
    expect(themeTs).toContain("dark: '#0a0a0a'");
  });

  test('built dist outputs include both / and /docs/ with rendered guide content', () => {
    const rootHtmlPath = join(SITE_DIR, 'dist/index.html');
    const docsHtmlPath = join(SITE_DIR, 'dist/docs/index.html');
    expect(existsSync(rootHtmlPath)).toBe(true);
    expect(existsSync(docsHtmlPath)).toBe(true);

    const rootHtml = readFileSync(rootHtmlPath, 'utf8');
    const docsHtml = readFileSync(docsHtmlPath, 'utf8');
    expect(rootHtml).toContain('/theme-init.js');
    expect(docsHtml).toContain('/theme-init.js');
    expect(docsHtml).not.toContain('<!-- contents -->');
    expect(docsHtml).not.toContain('<!-- guide -->');
    expect(docsHtml).toContain('id="soundboard"');
    expect(docsHtml).toContain('id="app-audio"');
    expect(docsHtml).toContain('href="#install-and-update"');
    const pictures = [...docsHtml.matchAll(/<img src="([^"]+)" alt="[^"]+"/g)].map((m) => m[1]);
    expect(pictures.length).toBeGreaterThan(0);
    for (const picture of pictures) expect(existsSync(join(SITE_DIR, 'dist', picture))).toBe(true);
  });

  test('both pages name one address, which the sitemap lists', () => {
    const sitemap = readFileSync(join(SITE_DIR, 'public/sitemap.xml'), 'utf8');
    for (const [file, path] of [['index.html', '/'], ['docs/index.html', '/docs/']]) {
      const html = readFileSync(join(SITE_DIR, 'dist', file), 'utf8');
      const url = `https://www.yap.rip${path}`;
      expect(html).toContain(`<link rel="canonical" href="${url}" />`);
      expect(html).toContain(`<meta property="og:url" content="${url}" />`);
      expect(sitemap).toContain(`<loc>${url}</loc>`);
      const description = html.match(/<meta name="description" content="([^"]+)"/)?.[1] ?? '';
      expect(description.length).toBeGreaterThan(70);
      expect(description.length).toBeLessThan(161);

      // Discord reads this for the color of its embed.
      expect(html).toContain('<meta name="theme-color" content="#A6FF00" />');

      // The share image exists at the size the page names, and shared links do not tie yap to one system.
      const image = html.match(/<meta property="og:image" content="https:\/\/www\.yap\.rip\/([^"]+)"/)?.[1] ?? '';
      const png = readFileSync(join(SITE_DIR, 'dist', image));
      expect([png.readUInt32BE(16), png.readUInt32BE(20)]).toEqual([1200, 630]);
      expect(html).toContain('<meta property="og:image:width" content="1200" />');
      expect(html).toContain('<meta property="og:image:height" content="630" />');
      expect(html.match(/<meta property="og:[^>]+>/g)?.join('\n')).not.toContain('Windows');
    }
    const data = readFileSync(join(SITE_DIR, 'dist/index.html'), 'utf8').match(/ld\+json">([\s\S]+?)<\/script>/)?.[1];
    expect(JSON.parse(data ?? '').name).toBe('yap');
  });
});
