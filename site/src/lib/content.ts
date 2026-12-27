// Everything the page says about yap, in one place. Facts come from the repo README and CHANGELOG.

// Shown until GitHub says which release is newest (see release.ts), and whenever it can't.
// It must name a published release, so its installer link works.
export const VERSION = '1.10a';

// The same release's full number, which its tag and installer carry.
const NUMBER = '1.10.0';

export const WIREDIN_URL = 'https://wiredin.dev';

// Where people who aren't on Windows are sent, and where releases and issues live.
export const GITHUB_URL = 'https://github.com/wiredincorp/yap';

// The installer attached to the GitHub release tagged v<NUMBER>.
export const DOWNLOAD_URL = `${GITHUB_URL}/releases/download/v${NUMBER}/yap-setup-${NUMBER}-x64-unsigned.exe`;

export const ISSUES_URL = `${GITHUB_URL}/issues`;

export const RUNTIMES = [
  {
    name: 'Microsoft Visual C++ Redistributable (x64)',
    href: 'https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist',
  },
];

export type Effect = {
  name: string;
  value: string;
  body: string;
  viz: 'noise' | 'highpass' | 'gate' | 'eq' | 'comp' | 'gain' | 'limit' | 'pitch';
};

export const EFFECTS: Effect[] = [
  {
    name: 'Noise suppression',
    value: 'No added delay',
    body: 'Fans, hum and room noise drop away. Your voice stays.',
    viz: 'noise',
  },
  { name: 'High-pass', value: '80 Hz', body: 'Cuts rumble, desk thumps and fan hum below your voice.', viz: 'highpass' },
  { name: 'Gate', value: '−50 dB', body: 'The space between words stays silent.', viz: 'gate' },
  { name: 'Parametric EQ', value: '16 bands', body: 'Drag up to sixteen bands, and let them move only when it gets loud.', viz: 'eq' },
  { name: 'Compressor', value: '3:1 · −20 dB', body: 'Loud and quiet, brought closer together.', viz: 'comp' },
  { name: 'Gain', value: '+4 dB', body: 'Make-up gain, set to the tenth of a decibel.', viz: 'gain' },
  { name: 'Limiter', value: '−1 dB ceiling', body: 'Sample-peak limiting. Nothing clips.', viz: 'limit' },
  { name: 'Pitch', value: '±2 octaves', body: 'A higher or lower voice, about 10 ms later.', viz: 'pitch' },
];

export const TOUR = [
  {
    key: 'Tabs',
    body: 'Mic, Headphones, Mixer and Soundboard, one click apart.',
    pin: { x: 67, y: 3.4 },
  },
  {
    key: 'Effects',
    body: 'Add effects or your own VST3 and VST2 plugins. Drag to reorder, pull sideways to remove.',
    pin: { x: 13, y: 53 },
  },
  {
    key: 'Edit',
    body: 'Click an effect to change it. Drag the dots and watch your voice move behind them.',
    pin: { x: 61, y: 37 },
  },
  {
    key: 'Mic',
    body: 'Pick your mic and your virtual mic in one place, right next to the meters.',
    pin: { x: 13, y: 95.5 },
  },
];

export const SPECS: [string, string][] = [
  ['Version', VERSION],
  ['Platform', 'Windows 11 x64'],
  ['Interface', 'Native, drawn on the GPU (GPUI, Rust)'],
  ['Audio engine', 'Rust, separate process'],
  ['Effects', 'Noise suppression, high-pass, gate, 16-band EQ, compressor, gain, limiter, pitch, Tune, reverb, delay, doubler, saturation'],
  ['Plugins', 'VST3 and VST2, sandboxed before joining the chain'],
  ['Routing', 'VB-CABLE, Virtual Audio Cable, Steam'],
  ['Presets', 'Seven starting points and six vocal chains, plus your own'],
  ['Appearance', 'Light, dark, system · Solid, Mica, Mica Alt, Acrylic'],
  ['Soundboard', 'Up to 96 sounds'],
  ['Hotkeys', 'From any app, with side mouse buttons'],
  ['Status', 'Stable'],
  ['Install', 'About 47 MB, per user, no admin prompt'],
  ['License', 'MIT OR Apache-2.0'],
];
