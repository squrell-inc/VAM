// The lab's trial of "HTML with data": {{path}}, {{money path}}, {{number path}}, {{date path}}, {{share path of path}},
// {{#each path}}...{{/each}} and {{#if path == "text"}}...{{else}}...{{/if}}. No code runs, and every value is escaped.
const esc = (v) => String(v ?? "").replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const get = (p, scope) => p.split(".").reduce((o, k) => (o !== null && typeof o === "object" && Object.hasOwn(o, k) ? o[k] : undefined), scope);
const FORMATS = {
  money: (v) => new Intl.NumberFormat("en-IE", { style: "currency", currency: "EUR" }).format(v),
  number: (v) => new Intl.NumberFormat("en").format(v),
  date: (v) => new Date(`${v}T12:00:00`).toLocaleDateString("en", { month: "short", day: "numeric" }),
  initials: (v) => String(v).split(/\s+/).map((w) => w[0]).slice(0, 2).join(""),
};
export function fill(text, data) {
  const parts = text.split(/(\{\{[^}]*\}\})/);
  let at = 0;
  const block = (ends) => {
    const nodes = [];
    while (at < parts.length) {
      const m = /^\{\{(.*)\}\}$/s.exec(parts[at]);
      const tag = m?.[1].trim();
      if (tag !== undefined && ends.includes(tag)) return nodes;
      at++;
      if (tag === undefined) { const t = parts[at - 1]; nodes.push(() => t); continue; }
      let g;
      if ((g = /^#each ([\w.]+)$/.exec(tag))) {
        const inner = block(["/each"]); at++;
        nodes.push((s) => { const list = get(g0(tag), s); if (!Array.isArray(list)) throw new Error(`no list ${g0(tag)}`); return list.map((item) => inner.map((n) => n({ ...s, item })).join("")).join(""); });
      } else if ((g = /^#if ([\w.]+) (==|!=) "([^"]*)"$/.exec(tag))) {
        const [, p, op, want] = g;
        const yes = block(["else", "/if"]);
        let no = [];
        if (parts[at] === "{{else}}") { at++; no = block(["/if"]); }
        at++;
        nodes.push((s) => ((String(get(p, s)) === want) === (op === "==") ? yes : no).map((n) => n(s)).join(""));
      } else if ((g = /^share ([\w.]+) of ([\w.]+) by (\w+)$/.exec(tag))) {
        const [, p, l, k] = g;
        nodes.push((s) => { const max = Math.max(1e-9, ...get(l, s).map((r) => Number(r[k]))); return `${Math.max(2, Math.round((100 * Number(get(p, s))) / max))}%`; });
      } else if ((g = /^(?:(money|number|date|initials) )?([\w.]+)$/.exec(tag))) {
        const [, f, p] = g;
        nodes.push((s) => { const v = get(p, s); if (v === undefined) throw new Error(`no field ${p}`); return esc(f ? FORMATS[f](v) : v); });
      } else throw new Error(`not understood: {{${tag}}}`);
    }
    if (ends.length) throw new Error(`missing {{${ends.at(-1)}}}`);
    return nodes;
  };
  const g0 = (tag) => tag.slice(6).trim();
  const scope = { data };
  return block([]).map((n) => n(scope)).join("");
}
