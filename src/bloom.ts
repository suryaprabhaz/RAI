let bloomSequence = 0;

// RAI's original bloom mark: an eight-lobed cloud-flower with an ice-white
// gradient and a deep navy play cutout. Built fresh per render so gradient and
// mask ids never collide when several marks appear on the same page.
const PLAY_PATH = "M43.5 35 L62.5 48 L43.5 61 Z";

function lobeCircles(): string {
  const circles: string[] = [];
  for (let index = 0; index < 8; index += 1) {
    const angle = (Math.PI / 4) * index;
    const cx = (48 + Math.cos(angle) * 19.5).toFixed(2);
    const cy = (48 + Math.sin(angle) * 19.5).toFixed(2);
    circles.push(`<circle cx="${cx}" cy="${cy}" r="19.5"/>`);
  }
  return circles.join("");
}

export function bloomSvg(className = ""): string {
  bloomSequence += 1;
  const id = `bloom${bloomSequence}`;
  const lobes = lobeCircles();
  const playTransform = 'transform="rotate(-8 48 48)"';
  return `<svg class="bloom ${className}" viewBox="0 0 96 96" aria-hidden="true" focusable="false">
  <defs>
    <linearGradient id="${id}-fill" x1="16%" y1="6%" x2="86%" y2="96%">
      <stop offset="0" stop-color="#ffffff"/>
      <stop offset=".34" stop-color="#e9f7ff"/>
      <stop offset=".62" stop-color="#a8ddff"/>
      <stop offset=".84" stop-color="#8ab2ff"/>
      <stop offset="1" stop-color="#c1b3ff"/>
    </linearGradient>
    <radialGradient id="${id}-shine" cx="33%" cy="23%" r="64%">
      <stop offset="0" stop-color="#ffffff" stop-opacity=".94"/>
      <stop offset=".48" stop-color="#ffffff" stop-opacity=".2"/>
      <stop offset="1" stop-color="#ffffff" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="${id}-play" x1="20%" y1="0%" x2="80%" y2="100%">
      <stop offset="0" stop-color="#173560"/>
      <stop offset="1" stop-color="#070f20"/>
    </linearGradient>
    <mask id="${id}-mask" maskUnits="userSpaceOnUse" x="0" y="0" width="96" height="96">
      <g fill="#ffffff">
        <circle cx="48" cy="48" r="29.5"/>
        ${lobes}
      </g>
      <g ${playTransform} fill="#000000" stroke="#000000" stroke-width="9" stroke-linejoin="round">
        <path d="${PLAY_PATH}"/>
      </g>
    </mask>
  </defs>
  <g ${playTransform}>
    <path d="${PLAY_PATH}" fill="url(#${id}-play)" stroke="url(#${id}-play)" stroke-width="9" stroke-linejoin="round"/>
  </g>
  <g mask="url(#${id}-mask)">
    <rect width="96" height="96" fill="url(#${id}-fill)"/>
    <rect width="96" height="96" fill="url(#${id}-shine)"/>
  </g>
</svg>`;
}
