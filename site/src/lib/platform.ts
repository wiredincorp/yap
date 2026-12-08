import { useSyncExternalStore } from 'react';
import { GITHUB_URL } from './content';
import { useRelease } from './release';

export type Arch = 'x64' | 'arm64' | 'x86' | 'unknown';
export type Platform = { windows: boolean; arch: Arch };

type UAData = {
  platform?: string;
  mobile?: boolean;
  getHighEntropyValues?: (hints: string[]) => Promise<{ architecture?: string; bitness?: string }>;
};

const uaData = () =>
  typeof navigator === 'undefined'
    ? undefined
    : (navigator as Navigator & { userAgentData?: UAData }).userAgentData;

/**
 * First guess from what's available synchronously. Most browsers on Windows on Arm still say
 * "Win64; x64" in the UA string, so Arm is only reliably known after the Client Hints lookup below.
 */
function guess(): Platform {
  if (typeof navigator === 'undefined') return { windows: true, arch: 'x64' };
  const ua = navigator.userAgent;
  const hints = uaData();
  const windows = hints?.platform
    ? hints.platform === 'Windows' && !hints.mobile
    : /Windows NT/i.test(ua) && !/Mobile|Phone/i.test(ua);
  if (!windows) return { windows, arch: 'unknown' };
  if (/ARM64|aarch64/i.test(ua)) return { windows, arch: 'arm64' };
  if (/Win64|WOW64|x64|amd64/i.test(ua)) return { windows, arch: 'x64' };
  return { windows, arch: hints ? 'unknown' : 'x86' };
}

let current = guess();
const listeners = new Set<() => void>();

// Chromium browsers can tell us the real CPU architecture. Ask once, then update everyone.
if (current.windows) {
  uaData()
    ?.getHighEntropyValues?.(['architecture', 'bitness'])
    .then(({ architecture, bitness }) => {
      const arch: Arch =
        architecture === 'arm' ? (bitness === '32' ? 'unknown' : 'arm64')
        : architecture === 'x86' ? (bitness === '32' ? 'x86' : 'x64')
        : current.arch;
      if (arch !== current.arch) {
        current = { ...current, arch };
        listeners.forEach((l) => l());
      }
    })
    .catch(() => {});
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

export const usePlatform = () => useSyncExternalStore(subscribe, () => current, () => current);

export type DownloadTarget = {
  supported: boolean;
  href: string;
  /** Open in a new tab (GitHub); the installer downloads in place. */
  external: boolean;
  /** Architecture shown next to "Windows": the visitor's own, when we know it. */
  archLabel: string;
  /** The installer is x64; Windows 11 on Arm runs it under emulation. */
  emulated: boolean;
};

/**
 * yap ships one x64 installer. It runs on x64 Windows and, emulated, on Windows 11 on Arm.
 * Everyone else (32-bit Windows, macOS, Linux, phones, tablets) gets the GitHub page instead.
 */
export function useDownload(): DownloadTarget {
  const { windows, arch } = usePlatform();
  const { url } = useRelease();
  if (!windows || arch === 'x86') {
    return { supported: false, href: GITHUB_URL, external: true, archLabel: '', emulated: false };
  }
  const arm = arch === 'arm64';
  return { supported: true, href: url, external: false, archLabel: arm ? 'Arm64' : 'x64', emulated: arm };
}

export const externalProps = (t: DownloadTarget) =>
  t.external ? { target: '_blank', rel: 'noopener noreferrer' } : {};
