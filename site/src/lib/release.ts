import { useSyncExternalStore } from 'react';
import { DOWNLOAD_URL, GITHUB_URL, VERSION } from './content';

/** The version the page offers and the installer it links to. */
export type Release = { version: string; url: string };

// Owner/repo, from the GitHub link, so the two never disagree.
const REPO = new URL(GITHUB_URL).pathname.replace(/^\/|\/$/g, '');
const API = `https://api.github.com/repos/${REPO}/releases?per_page=20`;
// The same names yap's own updater accepts.
const INSTALLER = /^yap-setup-(.+)-x64(-unsigned)?\.exe$/;
const CACHE_KEY = 'yap-latest-release';
const CACHE_MS = 10 * 60 * 1000;

type GitHubRelease = {
  draft: boolean;
  prerelease?: boolean;
  name?: string | null;
  tag_name: string;
  assets: { name: string; browser_download_url: string }[];
};

/**
 * Until GitHub answers, and whenever it can't (offline, rate limited), the page offers the
 * version it was built with. That one must always be a published release.
 */
let current: Release = { version: VERSION, url: DOWNLOAD_URL };
const listeners = new Set<() => void>();

function set(next: Release) {
  if (next.version === current.version && next.url === current.url) return;
  current = next;
  listeners.forEach((l) => l());
}

/** Whether version `a` is higher than `b`, as yap's own updater orders them. */
export function isHigher(a: string, b: string): boolean {
  const parts = (version: string) => {
    const [core, ...pre] = version.replace(/^v/, '').split('-');
    return { core: core.split('.').map(Number), pre: pre.join('-') };
  };
  const [x, y] = [parts(a), parts(b)];
  for (let i = 0; i < 3; i++) {
    if (x.core[i] !== y.core[i]) return x.core[i] > y.core[i];
  }
  // A release outranks its pre-releases.
  if (!x.pre || !y.pre) return !x.pre && !!y.pre;
  return x.pre.localeCompare(y.pre, 'en', { numeric: true }) > 0;
}

/**
 * The highest finished release that has a Windows installer attached. A pre-release is offered
 * only when there is no other: whoever wants those turns them on in yap.
 */
export function pickRelease(releases: GitHubRelease[]): Release | undefined {
  const isPre = (release: GitHubRelease) => !!release.prerelease || release.tag_name.includes('-');
  const inOrder = [...releases].sort((a, b) => {
    if (isPre(a) !== isPre(b)) return isPre(a) ? 1 : -1;
    if (isHigher(a.tag_name, b.tag_name)) return -1;
    return isHigher(b.tag_name, a.tag_name) ? 1 : 0;
  });
  for (const release of inOrder) {
    if (release.draft) continue;
    for (const asset of release.assets) {
      const match = INSTALLER.exec(asset.name);
      if (match && asset.browser_download_url.startsWith(`${GITHUB_URL}/releases/download/`)) {
        // Titled "yap 1.10a" for 1.10.0; the file name keeps the full number.
        const version = /^yap (\S+)$/.exec(release.name ?? '')?.[1] ?? match[1];
        return { version, url: asset.browser_download_url };
      }
    }
  }
  return undefined;
}

function cached(): Release | undefined {
  try {
    const saved = JSON.parse(sessionStorage.getItem(CACHE_KEY) ?? 'null');
    if (saved && Date.now() - saved.at < CACHE_MS) return saved.release;
  } catch {
    // Storage blocked or unreadable: ask GitHub instead.
  }
  return undefined;
}

// GitHub lists releases newest first. Asked once per visit, so one visitor never comes close to
// the API's 60 requests an hour.
if (typeof window !== 'undefined') {
  const saved = cached();
  if (saved) {
    set(saved);
  } else {
    fetch(API, { headers: { Accept: 'application/vnd.github+json' } })
      .then((r) => (r.ok ? r.json() : Promise.reject(new Error(String(r.status)))))
      .then((releases: GitHubRelease[]) => {
        const latest = pickRelease(releases);
        if (!latest) return;
        set(latest);
        try {
          sessionStorage.setItem(CACHE_KEY, JSON.stringify({ at: Date.now(), release: latest }));
        } catch {
          // Not cached; the next page load asks again.
        }
      })
      .catch(() => {});
  }
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

export const useRelease = () => useSyncExternalStore(subscribe, () => current, () => current);

const STAGES: Record<string, string> = { a: 'alpha', b: 'beta' };

/** "alpha" for 1.1.0-a or 1.0.0-alpha.2, "beta" for 2.0.0-beta.1, nothing for a stable version. */
export const stageOf = (version: string) => {
  const tag = /-([a-z]+)/i.exec(version)?.[1]?.toLowerCase();
  return tag && (STAGES[tag] ?? tag);
};
