// Everything the page says about yap, in one place. Facts come from the repo README and CHANGELOG.

// Shown until GitHub says which release is newest (see release.ts), and whenever it can't.
// It must name a published release, so its installer link works.
export const VERSION = '1.0.0-alpha.2';

export const WIREDIN_URL = 'https://wiredin.dev';

// Where people who aren't on Windows are sent, and where releases and issues live.
export const GITHUB_URL = 'https://github.com/wiredincorp/yap';

// The installer attached to the GitHub release tagged v<VERSION>.
export const DOWNLOAD_URL = `${GITHUB_URL}/releases/download/v${VERSION}/yap-setup-${VERSION}-x64-unsigned.exe`;

export const ISSUES_URL = `${GITHUB_URL}/issues`;

export const RUNTIMES = [
  { name: '.NET 10 Desktop Runtime (x64)', href: 'https://dotnet.microsoft.com/download/dotnet/10.0' },
  {
    name: 'Microsoft Visual C++ Redistributable (x64)',
    href: 'https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist',
  },
];

export type Effect = {
  name: string;
  value: string;
  body: string;
  viz: 'highpass' | 'gate' | 'eq' | 'comp' | 'gain' | 'limit';
};

export const EFFECTS: Effect[] = [
  { name: 'High-pass', value: '80 Hz', body: 'Cuts rumble, desk thumps and fan hum below your voice.', viz: 'highpass' },
  { name: 'Gate', value: '−50 dB', body: 'The space between words stays silent.', viz: 'gate' },
  { name: 'Parametric EQ', value: '8 bands', body: 'Drag up to eight bands right on the response curve.', viz: 'eq' },
  { name: 'Compressor', value: '3:1 · −20 dB', body: 'Loud and quiet, brought closer together.', viz: 'comp' },
  { name: 'Gain', value: '+4 dB', body: 'Make-up gain, set to the tenth of a decibel.', viz: 'gain' },
  { name: 'Limiter', value: '−1 dB ceiling', body: 'Sample-peak limiting. Nothing clips.', viz: 'limit' },
];

export const TOUR = [
  {
    key: 'Route',
    body: 'Pick your mic as Input and where to hear it as Output, right in the title bar.',
    pin: { x: 33, y: 3.5 },
  },
  {
    key: 'Chain',
    body: 'Stack effects and VST3 or VST2 plugins. Drag to reorder, switch each one on or off.',
    pin: { x: 14, y: 34 },
  },
  {
    key: 'Edit',
    body: 'Every effect has a graphical editor, docked here or in its own window.',
    pin: { x: 64, y: 40 },
  },
  {
    key: 'Meter',
    body: 'Meters with real ballistics: instant attack, steady release, peak hold.',
    pin: { x: 22, y: 95 },
  },
];

export const SPECS: [string, string][] = [
  ['Version', VERSION],
  ['Platform', 'Windows 11 x64'],
  ['Interface', 'WinUI 3, native'],
  ['Audio engine', 'Rust, separate process'],
  ['Effects', 'High-pass, gate, 8-band EQ, compressor, gain, limiter'],
  ['Plugins', 'VST3 and VST2, sandboxed before joining the chain'],
  ['Routing', 'VB-CABLE, Virtual Audio Cable, Steam'],
  ['Presets', 'Versioned JSON: save, load, import, export'],
  ['Appearance', 'Light, dark, system · Mica, Acrylic, Gradient · 100–150%'],
  ['Install', 'Per user, no admin prompt'],
  ['License', 'MIT OR Apache-2.0'],
];
