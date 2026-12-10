import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { PROJECT_COLORS } from '../shared/projects-schema';

// The style sheet is the source of the colors, so the test reads the file itself.
const css = readFileSync(new URL('./tokens.css', import.meta.url), 'utf8');

function block(selector: string): Map<string, string> {
  const start = css.indexOf(`${selector} {`);
  if (start < 0) throw new Error(`no ${selector} block`);
  const body = css.slice(css.indexOf('{', start) + 1, css.indexOf('\n}', start));
  return new Map([...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)].map(match => [match[1]!, match[2]!.trim()]));
}
const light = block(':root');
const themes = { light, dark: new Map([...light, ...block(':root[data-theme=dark]')]) };

type Rgb = readonly [number, number, number];
function hex(value: string | undefined): Rgb {
  if (!value || !/^#[0-9a-f]{6}$/i.test(value)) throw new Error(`not a hex color: ${value}`);
  return [1, 3, 5].map(index => parseInt(value.slice(index, index + 2), 16)) as unknown as Rgb;
}
/** color-mix(in srgb, top N%, base). */
const mix = (top: Rgb, base: Rgb, percent: number) => top.map((channel, index) => channel * percent / 100 + base[index]! * (1 - percent / 100)) as unknown as Rgb;
function luminance(color: Rgb): number {
  const [r, g, b] = color.map(channel => { const value = channel / 255; return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}
function contrast(a: Rgb, b: Rgb): number {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (high! + 0.05) / (low! + 0.05);
}
/** The percentage a token mixes the accent into the surface with. */
function accentShare(tokens: Map<string, string>, name: string): number {
  const match = /^color-mix\(in srgb, var\(--accent\) (\d+)%, var\(--surface\)\)$/.exec(tokens.get(name) ?? '');
  if (!match) throw new Error(`${name} is not an accent mix`);
  return Number(match[1]);
}

describe.each(Object.entries(themes))('%s theme', (_theme, tokens) => {
  const color = (name: string) => hex(tokens.get(name));
  const surfaces = ['--surface', '--chrome', '--window'] as const;

  it.each([...PROJECT_COLORS])('%s is readable as an indicator and as text', name => {
    const accent = color(`--c-${name}`), ink = color(`--c-${name}-ink`);
    const soft = mix(accent, color('--surface'), accentShare(tokens, '--accent-soft'));
    const selected = mix(accent, color('--surface'), accentShare(tokens, '--accent-sel'));
    // Rules, borders, icons and the root marker sit on the pane, the bars and the window.
    for (const surface of surfaces) expect(contrast(accent, color(surface)), `${name} on ${surface}`).toBeGreaterThanOrEqual(4.5);
    // Accent-colored text sits on the same surfaces, on fields and on the soft accent tint.
    for (const surface of [...surfaces, '--field']) expect(contrast(ink, color(surface)), `${name} text on ${surface}`).toBeGreaterThanOrEqual(4.5);
    expect(contrast(ink, soft), `${name} text on its tint`).toBeGreaterThanOrEqual(4.5);
    // A selected row keeps the normal text color on the accent tint; its folder icon stays a visible graphic.
    expect(contrast(color('--text'), selected), `text on a row selected in ${name}`).toBeGreaterThanOrEqual(4.5);
    expect(contrast(accent, selected), `${name} icon on its selected row`).toBeGreaterThanOrEqual(3);
  });

  it('keeps the Windows accent fallback readable as text', () => {
    for (const surface of [...surfaces, '--field']) expect(contrast(color('--c-windows-ink'), color(surface)), surface).toBeGreaterThanOrEqual(4.5);
    expect(contrast(color('--c-windows'), color('--surface'))).toBeGreaterThanOrEqual(3);
  });

  it('keeps secondary text, warnings and inactive selection readable', () => {
    for (const surface of [...surfaces, '--field', '--hover']) {
      expect(contrast(color('--text'), color(surface)), `text on ${surface}`).toBeGreaterThanOrEqual(4.5);
      expect(contrast(color('--text-2'), color(surface)), `secondary text on ${surface}`).toBeGreaterThanOrEqual(4.5);
      expect(contrast(color('--warn'), color(surface)), `warning on ${surface}`).toBeGreaterThanOrEqual(4.5);
    }
    expect(contrast(color('--text'), color('--sel-idle'))).toBeGreaterThanOrEqual(4.5);
    // Text field borders are the one line that must be seen to find the control.
    expect(contrast(color('--field-line'), color('--surface'))).toBeGreaterThanOrEqual(3);
  });
});

it('defines every project color in both themes and gives each an accent rule', () => {
  for (const name of PROJECT_COLORS) {
    for (const tokens of [light, block(':root[data-theme=dark]')]) {
      expect(tokens.has(`--c-${name}`), name).toBe(true);
      expect(tokens.has(`--c-${name}-ink`), name).toBe(true);
    }
    expect(css).toContain(`:root[data-accent=${name}] { --accent: var(--c-${name}); --accent-ink: var(--c-${name}-ink); }`);
  }
});
