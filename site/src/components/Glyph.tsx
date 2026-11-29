import type { SVGProps } from 'react';

// The black glyph from the yap brand board (assets/yap.svg), unchanged.
export const GLYPH =
  'M128 79C139.6 79 149 88.4 149 100V122C149 135 157 143 171 143H172V100C172 88.4 181.4 79 193 79C204.6 79 214 88.4 214 100V138C214 153 210 164 200 176L180 199C172.4 207.8 159.1 208.7 150.3 201.1C141.5 193.5 140.6 180.2 148.2 171.4L156 162.5C125 158 107 143 107 119V100C107 88.4 116.4 79 128 79Z';

export function Glyph(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="105 77 111 133" fill="currentColor" aria-hidden="true" {...props}>
      <path d={GLYPH} />
    </svg>
  );
}

/** The app icon: black glyph on the chartreuse tile. */
export function AppIcon(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="240 268 56 56" aria-hidden="true" {...props}>
      <rect x="240" y="268" width="56" height="56" rx="14" fill="#A6FF00" />
      <path
        d="M260 280.75C262.9 280.75 265.25 283.1 265.25 286V291.5C265.25 294.75 267.25 296.75 270.75 296.75H271V286C271 283.1 273.35 280.75 276.25 280.75C279.15 280.75 281.5 283.1 281.5 286V295.5C281.5 299.25 280.5 302 278 305L273 310.75C271.1 312.95 267.775 313.175 265.575 311.275C263.375 309.375 263.15 306.05 265.05 303.85L267 301.625C259.25 300.5 254.75 296.75 254.75 290.75V286C254.75 283.1 257.1 280.75 260 280.75Z"
        fill="#0A0A0A"
      />
    </svg>
  );
}
