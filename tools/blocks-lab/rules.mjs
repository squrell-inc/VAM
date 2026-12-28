// The lab's trial of a protocol for design: the agent is free in layout, size, shape and effect, and bound in colour and type.
// Each problem says what to write instead. A design with a problem is not used.
export function designProblems(css) {
  const plain = css.replace(/\/\*[\s\S]*?\*\//g, " ");
  const out = [];
  const find = (re, why) => { const m = re.exec(plain); if (m) out.push(`design.css: ${m[0].trim().slice(0, 60)}: ${why}`); };
  find(/\binfinite\b/i, "motion plays once; nothing may move for ever");
  find(/\b(?:animation|transition)[\w-]*\s*:[^;}]*?(?<![\w.-])(?:0*[2-9]|\d{2,})(?:\.\d+)?s\b/i, "motion takes less than 2 seconds");
  find(/@(import|font-face|namespace|layer)\b/i, "not allowed here");
  find(/url\(/i, "no pictures from CSS; use Image");
  find(/<\/?style/i, "not allowed here");
  find(/!important/i, "write a closer selector");
  find(/position\s*:\s*(fixed|sticky)/i, "the page keeps its own scroll");
  find(/#[0-9a-f]{3,8}\b(?=[^{}]*\})/i, "use a house colour: var(--h-main), --h-deep, --h-soft, --h-ink, --h-paper, --h-ground");
  find(/\b(rgb|hsl|oklch|oklab|lab|lch|hwb)a?\(/i, "use a house colour, or color-mix() of two of them");
  find(/font-family\s*:/i, "the company picks the letters");
  find(/font-size\s*:(?!\s*var\(--h-t[1-6]\))[^;}]+/i, "use var(--h-t1) to var(--h-t6)");
  find(/border-radius\s*:(?!\s*var\(--h-r[1-3]\)|\s*0\b)[^;}]+/i, "use var(--h-r1) to var(--h-r3)");
  return out;
}
