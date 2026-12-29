// Generated from Squrell-App feat/app-look c5bfa28 (src/pageframe/frameDocument.ts). Do not edit.
//#region src/services/pageTheme.ts
/** The VAM default theme (design 3): what the app shows when the node cannot answer. */
var DEFAULT_PAGE_THEME = {
	tokens: {
		brand: "#1F6FEB",
		brandText: "#FFFFFF",
		surface: "#FFFFFF",
		surfaceAlt: "#F6F7F9",
		text: "#1A1D21",
		muted: "#5B6470",
		border: "#E3E6EA",
		success: "#1A7F37",
		warning: "#9A6700",
		danger: "#CF222E",
		info: "#0969DA",
		fontBody: "Hanken Grotesk",
		fontHeading: "Hanken Grotesk",
		fontMono: "IBM Plex Mono",
		radius: "8px",
		spaceS: "8px",
		spaceM: "16px",
		spaceL: "32px"
	},
	locked: [],
	fonts: [],
	bundledFonts: []
};
//#endregion
//#region src/pageframe/looks.ts
var neutrals = (surfaceAlt, surface, text, muted, border) => ({
	surface,
	surfaceAlt,
	text,
	muted,
	border
});
var HANKEN = {
	fontBody: "Hanken Grotesk",
	fontHeading: "Hanken Grotesk"
};
var LOOKS = {
	clean: {
		label: "Clean",
		colours: {
			light: neutrals("#f6f7f9", "#ffffff", "#1a1d21", "#5b6470", "#e3e6ea"),
			dark: neutrals("#0d1117", "#161b22", "#eef2f7", "#9aa7b8", "#2a333f")
		},
		brand: "#1f6feb",
		...HANKEN,
		radius: "8px"
	},
	paper: {
		label: "Paper",
		colours: {
			light: neutrals("#f7f3ea", "#fffdf8", "#2b2620", "#6b6153", "#e2d9c7"),
			dark: neutrals("#171411", "#211d18", "#f3ede2", "#b3a796", "#3a332a")
		},
		brand: "#2f6b4f",
		fontBody: "Hanken Grotesk",
		fontHeading: "Source Serif 4",
		radius: "4px",
		shadow: "none",
		flat: true
	},
	soft: {
		label: "Soft",
		colours: {
			light: neutrals("#f3effb", "#ffffff", "#2a2140", "#665b80", "#ece5f8"),
			dark: neutrals("#14101f", "#1e182c", "#f1ecfb", "#aca0c6", "#332a4a")
		},
		brand: "#7a4fd0",
		...HANKEN,
		radius: "14px",
		shadow: "0 8px 22px -14px rgb(60 30 120 / 0.4)",
		noLines: true
	},
	slate: {
		label: "Slate",
		colours: {
			light: neutrals("#ffffff", "#ffffff", "#111827", "#59616e", "#cfd4dc"),
			dark: neutrals("#0b0c0e", "#121417", "#f3f4f6", "#a0a7b3", "#363b44")
		},
		brand: "#334155",
		fontBody: "IBM Plex Sans",
		fontHeading: "IBM Plex Sans",
		radius: "2px",
		shadow: "none",
		flat: true
	},
	bold: {
		label: "Bold",
		colours: {
			light: neutrals("#f7f5f3", "#ffffff", "#231a16", "#6a5c55", "#e8e0db"),
			dark: neutrals("#141110", "#1e1917", "#f6f0ed", "#b5a59d", "#3a302c")
		},
		brand: "#b83a12",
		...HANKEN,
		radius: "9px",
		colouredMenu: true
	}
};
var LOOK_NAMES = Object.keys(LOOKS);
/** The look of a theme. A name that this app doesn't know, from a newer VAM, is no look. */
var lookOf = (theme) => LOOK_NAMES.includes(theme.look) ? LOOKS[theme.look] : void 0;
//#endregion
//#region src/pageframe/pageColours.ts
var NEUTRALS = [
	"surface",
	"surfaceAlt",
	"text",
	"muted",
	"border"
];
var STATES = [
	"success",
	"warning",
	"danger",
	"info"
];
var HEX$1 = /^#[0-9A-Fa-f]{6}$/;
var BLACK = "#000000";
var WHITE = "#ffffff";
/** Dark text on a light button. */
var INK = "#10151d";
/** The backgrounds, text and lines of the look Clean (AL-R601). Light in normal contrast has the saved ones. */
var CLEAN = {
	"light high": {
		surface: "#ffffff",
		surfaceAlt: "#f0f0f0",
		text: "#000000",
		muted: "#2e2e2e",
		border: "#5c5c5c"
	},
	"dark normal": LOOKS.clean.colours.dark,
	"dark high": {
		surface: "#1c1c1c",
		surfaceAlt: "#000000",
		text: "#ffffff",
		muted: "#dcdcdc",
		border: "#a0a0a0"
	}
};
/** Good, careful, bad and info where the saved ones are not used (AL-R602). */
var STATE_COLOURS = {
	light: {
		success: "#1a7f37",
		warning: "#9a6700",
		danger: "#cf222e",
		info: "#0969da"
	},
	dark: {
		success: "#3fb950",
		warning: "#d29922",
		danger: "#ff7b72",
		info: "#58a6ff"
	}
};
/** The calm colours of a chart; the one nearest to the company colour is left out (AL-R604). */
var CALM = {
	light: {
		blue: "#257de0",
		aqua: "#00b894",
		magenta: "#ee7fac",
		green: "#008a17",
		violet: "#6a4ce2"
	},
	dark: {
		blue: "#338ced",
		aqua: "#00a888",
		magenta: "#e24d8b",
		green: "#0aac23",
		violet: "#9887ef"
	}
};
var CALM_NAMES = Object.keys(CALM.light);
var MODES = ["light", "dark"];
var channels = (hex) => [
	1,
	3,
	5
].map((i) => parseInt(hex.slice(i, i + 2), 16));
/** Linear light of a channel, 0 to 255. */
var LINEAR = Array.from({ length: 256 }, (_, v) => v / 255 <= .04045 ? v / 255 / 12.92 : ((v / 255 + .055) / 1.055) ** 2.4);
var linear = (v) => LINEAR[v];
/** `a` with the part `t` of `b`, as `color-mix(in srgb, ...)` mixes. */
function mix(a, b, t) {
	const to = channels(b);
	return `#${channels(a).map((v, i) => Math.round(v + (to[i] - v) * t).toString(16).padStart(2, "0")).join("")}`;
}
function luminance(hex) {
	const [r, g, b] = channels(hex).map(linear);
	return .2126 * r + .7152 * g + .0722 * b;
}
/** The contrast of two colours, 1 to 21 (WCAG 2). */
function contrast(a, b) {
	const [x, y] = [luminance(a), luminance(b)];
	return (Math.max(x, y) + .05) / (Math.min(x, y) + .05);
}
/** `colour` in steps of 2% towards `to`, up to the first that is right. */
function shift(colour, to, right) {
	for (let i = 0; i <= 50; i++) {
		const c = mix(colour, to, i / 50);
		if (right(c)) return c;
	}
	return to;
}
/** A badge: its text and its background, for a tone on `background` (`--b-deep` and `--b-tint` of blocks.css). */
var badge = (tone, text, background) => [mix(tone, text, .2), mix(background, tone, .12)];
/** The text on a button, white first. */
function textOn(button) {
	if (contrast(WHITE, button) >= 4.5) return WHITE;
	return contrast(WHITE, button) > contrast(INK, button) ? WHITE : INK;
}
/** The company colour as a menu, shifted until all text in it can be read (AL-R713). */
function menuColours(brand) {
	const text = textOn(brand);
	const of = (menu) => ({
		menu,
		text,
		quiet: mix(text, menu, .2),
		marked: mix(menu, text, .12),
		line: mix(menu, text, .25)
	});
	const readable = (menu) => {
		const { quiet, marked } = of(menu);
		const [under, strongest] = [mix(menu, text, .04), mix(marked, text, .05)];
		return contrast(text, strongest) >= 4.5 && [menu, under].every((b) => contrast(quiet, b) >= 4.5 && contrast(...badge(quiet, text, b)) >= 4.5);
	};
	return of(shift(brand, text === WHITE ? BLACK : WHITE, readable));
}
var away = (mode) => mode === "dark" ? WHITE : BLACK;
/** The saved colours, with VAM's own for one that is missing or not a colour. */
function savedColours(tokens) {
	const own = DEFAULT_PAGE_THEME.tokens;
	const read = (name) => {
		const v = tokens?.[name];
		return typeof v === "string" && HEX$1.test(v) ? v : own[name];
	};
	return Object.fromEntries([
		...NEUTRALS,
		...STATES,
		"brand",
		"brandText"
	].map((n) => [n, read(n)]));
}
var pick = (from) => Object.fromEntries(NEUTRALS.map((n) => [n, from[n]]));
function neutralsOf(saved, name) {
	if (saved.look && name === "light normal") return saved.look.colours.light;
	if (saved.look && name === "dark normal") return saved.look.colours.dark;
	if (name !== "light normal") return CLEAN[name];
	return pick([saved.surface, saved.surfaceAlt].every((b) => contrast(BLACK, b) >= 7 && contrast(saved.text, b) >= 4.5) ? { ...saved } : DEFAULT_PAGE_THEME.tokens);
}
/** Every colour but those of charts (AL-R601 to R603). */
function coloursOf(saved, mode, level) {
	const asSaved = mode === "light" && level === "normal";
	const least = level === "high" ? 7 : 4.5;
	const n = neutralsOf(saved, `${mode} ${level}`);
	const behind = [
		n.surface,
		n.surfaceAlt,
		mix(n.surface, n.text, .04)
	];
	const readable = (c) => behind.every((b) => contrast(c, b) >= least && contrast(...badge(c, n.text, b)) >= least);
	const fit = (c) => shift(c, away(mode), readable);
	const link = fit(saved.brand);
	let { brand, brandText } = saved;
	if (!asSaved) {
		const start = level === "high" ? link : shift(brand, WHITE, (c) => contrast(c, n.surface) >= 3);
		brandText = textOn(start);
		brand = shift(start, brandText === WHITE ? BLACK : WHITE, (c) => contrast(brandText, c) >= least);
	}
	const states = Object.fromEntries(STATES.map((s) => [s, fit(asSaved && !saved.look ? saved[s] : STATE_COLOURS[mode][s])]));
	return {
		...n,
		muted: fit(n.muted),
		raised: n.surface,
		link,
		brand,
		brandText,
		...states
	};
}
/** How the two common kinds of colour blindness see a colour (Machado 2009, full strength), on linear RGB. */
var SIGHT = {
	normal: [
		[
			1,
			0,
			0
		],
		[
			0,
			1,
			0
		],
		[
			0,
			0,
			1
		]
	],
	protan: [
		[
			.152286,
			1.052583,
			-.204868
		],
		[
			.114503,
			.786281,
			.099216
		],
		[
			-.003882,
			-.048116,
			1.051998
		]
	],
	deutan: [
		[
			.367322,
			.860646,
			-.227968
		],
		[
			.280085,
			.672501,
			.047413
		],
		[
			-.01182,
			.04294,
			.968881
		]
	]
};
function oklab(hex, sight) {
	const c = channels(hex).map(linear);
	const [r, g, b] = SIGHT[sight].map((row) => Math.min(1, Math.max(0, row[0] * c[0] + row[1] * c[1] + row[2] * c[2])));
	const l = Math.cbrt(.4122214708 * r + .5363325363 * g + .0514459929 * b);
	const m = Math.cbrt(.2119034982 * r + .6806995451 * g + .1073969566 * b);
	const s = Math.cbrt(.0883024619 * r + .2817188376 * g + .6299787005 * b);
	return [
		.2104542553 * l + .793617785 * m - .0040720468 * s,
		1.9779984951 * l - 2.428592205 * m + .4505937099 * s,
		.0259040371 * l + .7827717662 * m - .808675766 * s
	];
}
/** How far apart two colours look, in OKLab times 100. */
function distance(a, b, sight) {
	const [x, y] = [oklab(a, sight), oklab(b, sight)];
	return 100 * Math.hypot(x[0] - y[0], x[1] - y[1], x[2] - y[2]);
}
/** The same for the person who tells the two apart least well. */
var leastDistance = (a, b) => Math.min(...Object.keys(SIGHT).map((s) => distance(a, b, s)));
var orders = (names) => names.length === 0 ? [[]] : names.flatMap((n) => orders(names.filter((x) => x !== n)).map((rest) => [n, ...rest]));
/** The company colour (`main`) and the calm colours, each strong enough on both backgrounds of its set. */
function strong(saved, mode, level) {
	const { surface, surfaceAlt } = neutralsOf(saved, `${mode} ${level}`);
	const least = level === "high" ? 4.5 : 3;
	const fit = (c) => shift(c, away(mode), (x) => contrast(x, surface) >= least && contrast(x, surfaceAlt) >= least);
	return Object.fromEntries(Object.entries({
		main: saved.brand,
		...CALM[mode]
	}).map(([name, c]) => [name, fit(c)]));
}
/**
* The names of series 2 to 5: without the calm colour nearest to the company colour, in the order whose neighbours
* differ most. Chosen once, over light and dark together, so a series keeps its colour name when you switch.
*/
function chartOrder(saved) {
	const sets = MODES.map((mode) => strong(saved, mode, "normal"));
	const near = (name) => Math.min(...sets.map((s) => distance(s.main, s[name], "normal")));
	const nearest = CALM_NAMES.reduce((a, b) => near(b) < near(a) ? b : a);
	const rest = CALM_NAMES.filter((n) => n !== nearest);
	const apart = /* @__PURE__ */ new Map();
	for (const a of ["main", ...rest]) for (const b of rest) apart.set(`${a} ${b}`, Math.min(...sets.map((s) => leastDistance(s[a], s[b]))));
	let best = {
		order: rest,
		score: -1
	};
	for (const order of orders(rest)) {
		const score = Math.min(...order.map((name, i) => apart.get(`${i === 0 ? "main" : order[i - 1]} ${name}`)));
		if (score > best.score) best = {
			order,
			score
		};
	}
	return best.order;
}
var last = null;
/** The four sets of a saved theme and its look. The last answer is kept: a dashboard asks for the same one for each widget. */
function pageColours(tokens, look) {
	const saved = {
		...savedColours(tokens),
		look
	};
	const key = JSON.stringify(saved);
	if (last?.key === key) return last.sets;
	const order = chartOrder(saved);
	const set = (mode, level) => {
		const colours = coloursOf(saved, mode, level);
		const series = strong(saved, mode, level);
		return {
			...colours,
			chart: [
				series.main,
				...order.map((n) => series[n]),
				colours.muted
			]
		};
	};
	const sets = {
		"light normal": set("light", "normal"),
		"light high": set("light", "high"),
		"dark normal": set("dark", "normal"),
		"dark high": set("dark", "high")
	};
	last = {
		key,
		sets
	};
	return sets;
}
//#endregion
//#region src/pageframe/pageFonts.ts
/**
* Which fonts a page gets (PP-R67, AL-R130, AL-R131). A document or a deck gets the families it names. A page that
* VAM drew from Blocks also gets the theme's, and only the files that its text can use.
*/
/** Family names: alphanumerics, space, `.`, `_`, `-`; the theme's charset, at most 64 chars. */
var FAMILY = /^[A-Za-z0-9 ._-]{1,64}$/;
var isSafeFamily = (family) => typeof family === "string" && FAMILY.test(family);
/** The outer element of a page drawn from Blocks. */
var BLOCKS_PAGE = /^\s*<main(?:\s[^>]*?)?\sclass="(?:[^"]*\s)?vam-b-page(?:\s[^"]*)?"/i;
var isBlocksPage = (page) => typeof page.body === "string" && BLOCKS_PAGE.test(page.body);
var namedBy = (page) => (Array.isArray(page.fonts) ? page.fonts : []).filter(isSafeFamily);
var token = (theme, name) => [theme.tokens?.[name]].filter(isSafeFamily);
/** The families that may stand in the page's `@font-face` rules. */
function allowedFamilies(page, theme) {
	const theirs = isBlocksPage(page) ? [
		"fontBody",
		"fontHeading",
		"fontMono"
	].flatMap((t) => token(theme, t)) : [];
	return /* @__PURE__ */ new Set([...namedBy(page), ...theirs]);
}
//#endregion
//#region src/pageframe/spec/runtime.js?raw
var runtime_default = "/* VAM page runtime, bridge v1 (design 4.3 and 4.4). ES2020, no build step, inline in the frame.\n *\n * The page is untrusted HTML: it can give any element any `id` or `name`, so this file never reads\n * `form.elements`, `form.action`, `document.body`, `document.currentScript` or any other property\n * that page markup can shadow by `id` or `name`, and it reaches no global except through `window`.\n * Everything it needs is captured once, at boot, from `window` and the prototypes, and used with\n * `call` semantics so a clobbering `<input name=\"querySelectorAll\">` does nothing.\n * It reads only `data-vam-*` attributes and ids named by them.\n */\n(function () {\n  'use strict';\n  const W = window;\n  const D = W.document;\n  const { Element, Node, Document, Event, EventTarget, FormData, TextEncoder, ResizeObserver, JSON, Math, Array, Object, Map, WeakMap, Number, Date,\n    Set, String, HTMLTableCellElement, HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement, HTMLElement, HTMLDialogElement, DOMTokenList,\n    DOMParser } = W;\n  const PARENT = W.parent;\n  const setTimer = W.setTimeout.bind(W);\n  const clearTimer = W.clearTimeout.bind(W);\n  const subtle = W.crypto && W.crypto.subtle;\n  const randomBytes = (n) => W.crypto.getRandomValues(new W.Uint8Array(n));\n  const uuid = () => {\n    if (W.crypto.randomUUID) return W.crypto.randomUUID();\n    const b = randomBytes(16);\n    b[6] = (b[6] & 15) | 64;\n    b[8] = (b[8] & 63) | 128;\n    const h = Array.prototype.map.call(b, (x) => (x + 256).toString(16).slice(1)).join('');\n    return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;\n  };\n  const printWindow = W.print.bind(W);\n  const scrollWindow = W.scrollTo.bind(W);\n  const selection = W.getSelection.bind(W);\n  const beside = W.matchMedia ? W.matchMedia('(min-width: 1000px)') : { matches: false };\n\n  const uncurry = Function.prototype.bind.bind(Function.prototype.call);\n  const get = (proto, name) => uncurry(Object.getOwnPropertyDescriptor(proto, name).get);\n  const set = (proto, name) => uncurry(Object.getOwnPropertyDescriptor(proto, name).set);\n  const getAttr = uncurry(Element.prototype.getAttribute);\n  const setAttr = uncurry(Element.prototype.setAttribute);\n  const rmAttr = uncurry(Element.prototype.removeAttribute);\n  const hasAttr = uncurry(Element.prototype.hasAttribute);\n  const closest = uncurry(Element.prototype.closest);\n  const qsa = uncurry(Element.prototype.querySelectorAll);\n  const qs = uncurry(Element.prototype.querySelector);\n  const rect = uncurry(Element.prototype.getBoundingClientRect);\n  const scrollTo = uncurry(Element.prototype.scrollIntoView);\n  const append = uncurry(Node.prototype.appendChild);\n  const insertBefore = uncurry(Node.prototype.insertBefore);\n  const removeChild = uncurry(Node.prototype.removeChild);\n  const childNodes = get(Node.prototype, 'childNodes');\n  const parentOf = get(Node.prototype, 'parentNode');\n  const adopt = uncurry(Document.prototype.adoptNode);\n  const bodyOf = get(Document.prototype, 'body');\n  const activeOf = get(Document.prototype, 'activeElement');\n  const attributes = get(Element.prototype, 'attributes');\n  const attrName = get(W.Attr.prototype, 'name');\n  const focusEl = uncurry(HTMLElement.prototype.focus);\n  const hidePopover = HTMLElement.prototype.hidePopover ? uncurry(HTMLElement.prototype.hidePopover) : () => {};\n  const showPopover = HTMLElement.prototype.showPopover ? uncurry(HTMLElement.prototype.showPopover) : null;\n  const showModal = HTMLDialogElement ? uncurry(HTMLDialogElement.prototype.showModal) : null;\n  const closeModal = HTMLDialogElement ? uncurry(HTMLDialogElement.prototype.close) : null;\n  const visible = Element.prototype.checkVisibility ? uncurry(Element.prototype.checkVisibility) : (el) => rect(el).height > 0;\n  const matches = uncurry(Element.prototype.matches);\n  const contains = uncurry(Node.prototype.contains);\n  const before = get(Element.prototype, 'previousElementSibling');\n  const parser = new DOMParser();\n  const parseHtml = uncurry(DOMParser.prototype.parseFromString);\n  const dQsa = uncurry(Document.prototype.querySelectorAll);\n  const dQs = uncurry(Document.prototype.querySelector);\n  const byId = uncurry(Document.prototype.getElementById);\n  const preventDefault = uncurry(Event.prototype.preventDefault);\n  const listen = uncurry(EventTarget.prototype.addEventListener);\n  const unlisten = uncurry(EventTarget.prototype.removeEventListener);\n  const nodeType = get(Node.prototype, 'nodeType');\n  const textOf = get(Node.prototype, 'textContent');\n  const setText = set(Node.prototype, 'textContent');\n  const children = get(Element.prototype, 'children');\n  const localName = get(Element.prototype, 'localName');\n  const classList = get(Element.prototype, 'classList');\n  const addClass = uncurry(DOMTokenList.prototype.add);\n  const removeClass = uncurry(DOMTokenList.prototype.remove);\n  const cellIndex = get(HTMLTableCellElement.prototype, 'cellIndex');\n  const root = get(Document.prototype, 'documentElement')(D);\n  const script = get(Document.prototype, 'currentScript')(D);\n  const slice = uncurry(Array.prototype.slice);\n  const list = (nodes) => slice(nodes);\n  const isEl = (n) => !!n && nodeType(n) === 1;\n  const inputValue = get(HTMLInputElement.prototype, 'value');\n  const setInputValue = set(HTMLInputElement.prototype, 'value');\n  const checked = get(HTMLInputElement.prototype, 'checked');\n  const setChecked = set(HTMLInputElement.prototype, 'checked');\n  const areaValue = get(HTMLTextAreaElement.prototype, 'value');\n  const setAreaValue = set(HTMLTextAreaElement.prototype, 'value');\n  const selectValue = get(HTMLSelectElement.prototype, 'value');\n  const setSelectValue = set(HTMLSelectElement.prototype, 'value');\n\n  const MIN_HEIGHT = 40;\n  const MAX_HEIGHT = 20000;\n  const MAX_VALUES_BYTES = 16384;\n  const MAX_URL = 2048;\n  const MAX_MESSAGE = 1024;\n  const MAX_BODY = 1048576; // render: 1 MiB of UTF-8\n  const CLICK_ID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;\n  const SIZE_INTERVAL = 34; // 30 per second\n  const SCROLL_INTERVAL = 100; // 10 per second\n  // In fixed mode the person scrolls for minutes. The app drops what is over 10 per second as it reads it, and stops\n  // a page after 100 drops, so a slower rate leaves room for an app that is busy for a second (AL-R125).\n  const SCROLLED_INTERVAL = 250;\n  const OPEN_DEDUPE = 400; // a double click on the same url sends one open\n  const ASK_INTERVAL = 1100; // 1 per second; a little more, so the app never counts two as too fast\n  const ACTION_TIMEOUT = 30000;\n  const LAUNCH_TIME = 1000;\n  const HASH = /^[0-9a-f]{64}$/;\n\n  const view = { mode: 'fixed', readOnly: false, screen: null, inited: false, menu: false };\n  const pending = new Map();\n  const sorts = new WeakMap();\n\n  function send(type, fields) {\n    const message = Object.assign({ vam: 'bridge', v: 1, type }, fields);\n    PARENT.postMessage(message, '*');\n  }\n  const attr = (el, name) => getAttr(el, name);\n  const hide = (el) => setAttr(el, 'hidden', '');\n  const show = (el) => rmAttr(el, 'hidden');\n  const isHidden = (el) => hasAttr(el, 'hidden');\n  const scrollY = () => Math.max(0, Math.round(Number(W.scrollY) || 0));\n\n  /* Screens (PP-R13) */\n  const screens = () => list(dQsa(D, '[data-vam-screen]'));\n  function showScreen(name) {\n    const all = screens();\n    if (!all.some((s) => attr(s, 'data-vam-screen') === name)) return false;\n    all.forEach((s) => (attr(s, 'data-vam-screen') === name ? show(s) : hide(s)));\n    view.screen = name;\n    if (view.menu && fixed()) {\n      list(dQsa(D, '[data-vam-go]')).forEach((el) => {\n        if (attr(el, 'data-vam-go') === name) setAttr(el, 'aria-current', 'page');\n        else if (attr(el, 'aria-current') === 'page') rmAttr(el, 'aria-current');\n      });\n    }\n    return true;\n  }\n  /* A page that marks one of its `data-vam-go` items has a menu, and the script keeps the mark right (AL-R212).\n     Only in an app, which is shown in fixed mode: documents and decks stay as they are. */\n  const fixed = () => view.inited && view.mode === 'fixed';\n  const readMenu = () => { view.menu = !!dQs(D, '[data-vam-go][aria-current=\"page\"]'); };\n  /* The person chooses a screen: with a menu it starts at its top, and the list it was chosen in closes */\n  function goTo(el) {\n    const was = view.screen;\n    if (!showScreen(attr(el, 'data-vam-go'))) return;\n    endLaunch();\n    screens().filter(isHidden).forEach(leaveRow);\n    if (!fixed()) return;\n    const popup = view.menu ? closest(el, '[popover]') : null;\n    if (popup) { try { hidePopover(popup); } catch (e) { /* it is closed already */ } }\n    if (view.screen === was) return;\n    if (view.menu) scrollWindow(0, 0);\n    sendScroll(view.menu ? 0 : scrollY(), SCROLLED_INTERVAL);\n  }\n\n  /* The app marks the first document of an app, and its style plays the launch while the mark is there (AL-R250) */\n  const endLaunch = () => rmAttr(root, 'data-vam-launch');\n\n  /* Toggle (PP-R13) */\n  function syncToggle(button) {\n    const target = byId(D, attr(button, 'data-vam-toggle'));\n    if (target) setAttr(button, 'aria-expanded', isHidden(target) ? 'false' : 'true');\n  }\n  function toggle(button) {\n    const target = byId(D, attr(button, 'data-vam-toggle'));\n    if (!target) return;\n    if (isHidden(target)) show(target);\n    else hide(target);\n    syncToggle(button);\n    if (isHidden(target)) leaveRow(target);\n  }\n\n  /* Sort (PP-R13): number when every cell is one, else text; same header again reverses. */\n  const NUMBER = /^[-+]?(\\d+\\.?\\d*|\\.\\d+)(e[-+]?\\d+)?$/i;\n  const numberOf = (text) => {\n    const s = text.trim().replace(/[\\s,$€£%]/g, '');\n    return NUMBER.test(s) ? Number(s) : NaN;\n  };\n  function sortTable(table, th) {\n    const index = cellIndex(th);\n    const last = sorts.get(table);\n    const dir = last && last.index === index && last.dir === 'asc' ? 'desc' : 'asc';\n    sorts.set(table, { index, dir });\n    list(qsa(table, 'tbody')).forEach((body) => {\n      const rows = list(children(body)).filter((r) => localName(r) === 'tr');\n      const keyed = rows.map((row) => {\n        const cell = children(row)[index];\n        return { row, text: cell ? textOf(cell).trim() : '' };\n      });\n      const numeric = keyed.length > 0 && keyed.every((k) => !Number.isNaN(numberOf(k.text)));\n      keyed.sort((a, b) => {\n        const c = numeric ? numberOf(a.text) - numberOf(b.text) : a.text.localeCompare(b.text, undefined, { numeric: true, sensitivity: 'base' });\n        return dir === 'asc' ? c : -c;\n      });\n      keyed.forEach((k) => append(body, k.row));\n    });\n    list(qsa(table, 'th')).forEach((h) => rmAttr(h, 'aria-sort'));\n    setAttr(th, 'aria-sort', dir === 'asc' ? 'ascending' : 'descending');\n  }\n\n  /* Filter (PP-R13): rows or children of #id whose text lacks the input text get `hidden`. */\n  function applyFilter(input) {\n    const container = byId(D, attr(input, 'data-vam-filter'));\n    if (!container) return;\n    const needle = inputValue(input).trim().toLowerCase();\n    let rows = list(qsa(container, 'tbody > tr'));\n    if (rows.length === 0) rows = list(children(container));\n    leaveOut(input, rows.filter((r) => needle !== '' && !textOf(r).toLowerCase().includes(needle)));\n  }\n  /* A row shows when neither the search of its list nor the choice of a Filter leaves it out (AL-R331) */\n  const leftOut = new Map();\n  function leaveOut(by, rows) {\n    const was = leftOut.get(by) || [];\n    leftOut.set(by, rows);\n    const out = new Set(Array.from(leftOut.values()).flat());\n    was.forEach((r) => { if (!out.has(r)) show(r); });\n    rows.forEach(hide);\n    list(dQsa(D, '[data-vam-none]')).forEach((line) => {\n      const all = list(qsa(before(line), '[data-vam-is]'));\n      if (all.length > 0 && all.every(isHidden)) show(line);\n      else hide(line);\n    });\n    leaveRow(null);\n  }\n  function pick(radio) {\n    const scope = byId(D, attr(radio, 'data-vam-pick'));\n    if (!scope || !checked(radio)) return;\n    const value = attr(radio, 'value');\n    leaveOut(scope, list(qsa(scope, '[data-vam-is]')).filter((r) => value !== '' && attr(r, 'data-vam-is') !== value));\n  }\n\n  /* Pop-ups (AL-R300 to R305). A box is the pop-up of a Dialog or a Detail; one is open at a time. What an agent drew\n     in its own HTML is never one of ours, so it never keeps new data back. */\n  let current = null; // the open box: { box, opener }\n  let held = null; // the newest `render` that waits for the pop-ups to close\n  const drawn = new WeakMap(); // the fields of a box as they were drawn\n  const isOpen = (el) => { try { return hasAttr(el, 'open') || matches(el, ':popover-open'); } catch (e) { return hasAttr(el, 'open'); } };\n  const isBox = (el) => localName(el) === 'dialog' && !!qs(el, '[data-vam-close]'); // only VAM can write that mark\n  const popUps = () => list(dQsa(D, 'dialog,.vam-b-menu,.vam-b-confirm,.vam-b-morelist')).filter((el) => isOpen(el)\n    && (localName(el) !== 'dialog' || isBox(el)) && !closest(el, '.vam-b-html'));\n  const isPanel = (box) => hasAttr(box, 'popover');\n  const isOver = (box) => hasAttr(box, 'open');\n  const live = (turn) => !!turn && turn === current && isOpen(turn.box);\n  /* The open box that holds `el`, or null */\n  const turnOf = (el) => (live(current) && contains(current.box, el) ? current : null);\n  /* What the person fills in: not the tabs in a box, and not the search of a list there */\n  const isField = (c) => !hasAttr(c, 'data-vam-filter') && (attr(c, 'type') !== 'radio' || !!closest(c, 'form'));\n  const isChanged = (box) => (drawn.get(box) || []).some(([c, was]) => JSON.stringify(readControl(c)) !== JSON.stringify(was));\n  function shut(el) {\n    try {\n      if (isOver(el)) closeModal(el);\n      else hidePopover(el);\n    } catch (e) { /* it is closed already */ }\n  }\n  const shutMenus = () => popUps().forEach((el) => { if (!current || el !== current.box) shut(el); });\n  function put(box) {\n    if (isPanel(box) && beside.matches && showPopover) showPopover(box);\n    else showModal(box);\n  }\n  function openBox(opener) {\n    const box = byId(D, attr(opener, 'data-vam-open'));\n    if (!box || !showModal || isOpen(box) || hasAttr(root, 'data-vam-widget')) return;\n    popUps().forEach(shut);\n    endLaunch();\n    if (!drawn.has(box)) drawn.set(box, list(qsa(box, CONTROLS)).filter(isField).map((c) => [c, readControl(c)]));\n    current = { box, opener };\n    put(box);\n    const field = isPanel(box) ? null : list(qsa(box, 'input,select,textarea')).find((c) => attr(c, 'type') !== 'hidden');\n    focusEl(field || box);\n  }\n  /* Close the open box, and give the focus back to its button */\n  function closeBox() {\n    if (!current) return;\n    const { box, opener } = current;\n    current = null;\n    popUps().forEach((p) => { if (p === box || contains(box, p)) shut(p); });\n    focusEl(opener, { preventScroll: true });\n  }\n  /* A panel whose row nobody sees any more closes (AL-R305). `part` is the screen, the tabs or the section that was\n     left. Without it a choice or a search hid the row, and then a panel with typed text stays. */\n  function leaveRow(part) {\n    if (!live(current) || !isPanel(current.box) || visible(current.opener)) return;\n    if (part ? !contains(part, current.opener) : isChanged(current.box)) return;\n    closeBox();\n    letIn();\n  }\n  function letIn() {\n    if (!held || popUps().length > 0) return;\n    const { m, p } = held;\n    held = null;\n    swap(m, p);\n  }\n  /* A pop-up closed, also one that the browser closed, or a section */\n  function onToggle(e) {\n    const el = e.target;\n    if (current && !isOpen(current.box)) closeBox();\n    // An agent's own button can name a box of ours. Only our marks open one, else nothing could close it.\n    if (isEl(el) && isBox(el) && isOpen(el) && !(current && el === current.box)) shut(el);\n    if (isEl(el) && localName(el) === 'details' && !hasAttr(el, 'open')) leaveRow(el);\n    letIn();\n  }\n  /* The app became wider or narrower than 1,000 px: a panel moves, and keeps its text and the focus */\n  function onWidth() {\n    if (!live(current) || !isPanel(current.box)) return;\n    const el = activeOf(D);\n    shut(current.box);\n    put(current.box);\n    if (isEl(el) && contains(current.box, el)) focusEl(el);\n  }\n\n  /* Auto height (PP-R14) */\n  let lastHeight = -1;\n  let lastSent = 0;\n  let sizeTimer = 0;\n  function measure() {\n    const h = Math.ceil(rect(root).height);\n    return Math.min(MAX_HEIGHT, Math.max(MIN_HEIGHT, Number.isFinite(h) ? h : MIN_HEIGHT));\n  }\n  function sendSize() {\n    sizeTimer = 0;\n    const height = measure();\n    if (height === lastHeight) return;\n    const wait = lastSent + SIZE_INTERVAL - Date.now();\n    if (wait > 0) {\n      if (!sizeTimer) sizeTimer = setTimer(sendSize, wait);\n      return;\n    }\n    lastHeight = height;\n    lastSent = Date.now();\n    send('size', { height });\n  }\n  function watchSize() {\n    if (ResizeObserver) new ResizeObserver(sendSize).observe(root);\n    listen(W, 'resize', sendSize, false);\n    sendSize();\n  }\n\n  /* scroll is at most 10/s: the latest y wins and goes out when the interval has passed */\n  let lastScroll = 0;\n  let scrollTimer = 0;\n  let scrollNext = 0;\n  let toldScreen = null; // the screen the app knows\n  function flushScroll() {\n    scrollTimer = 0;\n    lastScroll = Date.now();\n    const place = { y: scrollNext };\n    // The app needs the screen to build an app again at the same place (AL-R213)\n    if (fixed() && (view.screen !== null || toldScreen !== null)) place.screen = toldScreen = view.screen;\n    send('scroll', place);\n  }\n  function sendScroll(y, interval = SCROLL_INTERVAL) {\n    scrollNext = y;\n    if (scrollTimer) return;\n    const wait = lastScroll + interval - Date.now();\n    if (wait > 0) scrollTimer = setTimer(flushScroll, wait);\n    else flushScroll();\n  }\n  /* fixed mode: the frame itself scrolls, and the app keeps the place for the next build of the page (AL-R125) */\n  function onScroll() {\n    const y = scrollY();\n    if (y !== scrollNext) sendScroll(y, SCROLLED_INTERVAL);\n  }\n  const opened = new Map();\n\n  /* Links: `#id` is handled here (no webview follows it in the frame, 1a), `data-vam-href` asks the app */\n  function hashLink(link) {\n    let id = attr(link, 'href').slice(1);\n    try { id = decodeURIComponent(id); } catch (e) { /* keep the raw id */ }\n    const target = id === '' ? null : byId(D, id);\n    if (id !== '' && !target) return;\n    if (view.mode === 'auto') sendScroll(target ? Math.max(0, Math.round(rect(target).top + scrollY())) : 0);\n    else if (target) scrollTo(target, { block: 'start' });\n    else W.scrollTo(0, 0);\n  }\n\n  /* Actions (design 4.3): disable while pending, on error restore the fields and show the message */\n  const CONTROLS = 'input,select,textarea,button';\n  const readControl = (c) => {\n    const n = localName(c);\n    return n === 'input' ? { value: inputValue(c), checked: checked(c) } : n === 'textarea' ? { value: areaValue(c) } : n === 'select' ? { value: selectValue(c) } : {};\n  };\n  const writeControl = (c, s) => {\n    try {\n      const n = localName(c);\n      if (n === 'input') {\n        if ((attr(c, 'type') || '').toLowerCase() === 'file') return; // a script may not set a file input\n        setInputValue(c, s.value);\n        setChecked(c, s.checked);\n      } else if (n === 'textarea') setAreaValue(c, s.value);\n      else if (n === 'select') setSelectValue(c, s.value);\n    } catch (e) { /* one control failing must not stop the rest */ }\n  };\n  const messageEl = (el) => {\n    const form = closest(el, 'form');\n    return (form && qs(form, '[data-vam-message]')) || dQs(D, '[data-vam-message]');\n  };\n  function formValues(form) {\n    const values = Object.create(null);\n    new FormData(form).forEach((v, k) => { if (typeof v === 'string') values[k] = v; });\n    return values;\n  }\n  function startAction(el, form) {\n    const name = attr(el, 'data-vam-action');\n    let values = Object.create(null);\n    if (form) values = formValues(form);\n    else if (hasAttr(el, 'name')) values[attr(el, 'name')] = attr(el, 'value') || '';\n    const scope = form || el;\n    const msg = messageEl(el);\n    if (new TextEncoder().encode(JSON.stringify(values)).length > MAX_VALUES_BYTES) {\n      if (msg) setText(msg, 'There is too much data to send.');\n      return;\n    }\n    const targets = form ? list(qsa(form, CONTROLS)) : [el];\n    const snapshot = targets.map((c) => [c, readControl(c)]);\n    const disabled = targets.filter((c) => !hasAttr(c, 'disabled'));\n    const clickId = uuid();\n    disabled.forEach((c) => setAttr(c, 'disabled', ''));\n    const timer = setTimer(() => expireAction(clickId), ACTION_TIMEOUT);\n    // The pressed form's action name finds the message box again after a `render` (PL-R21).\n    const pressedForm = form || closest(el, 'form');\n    const formAction = pressedForm ? attr(pressedForm, 'data-vam-action') : null;\n    // The box it was pressed in, or the panel it was pressed beside (AL-R303, R304)\n    const turn = turnOf(scope);\n    pending.set(clickId, { scope, snapshot, disabled, msg, timer, formAction, turn, panel: turn ? null : current });\n    send('action', { name, values, clickId, state: { screen: view.screen, scrollY: scrollY() } });\n  }\n  /* No answer yet: re-enable. A late answer still closes its box, for an outside action can wait long for a yes. */\n  function expireAction(clickId) {\n    const p = pending.get(clickId);\n    if (!p) return;\n    p.disabled.forEach((c) => rmAttr(c, 'disabled'));\n    p.disabled = [];\n    p.late = true;\n  }\n  function finishAction(m) {\n    const p = freePress(m.clickId);\n    if (!p) return;\n    const message = typeof m.message === 'string' ? m.message : '';\n    if (!m.ok && !p.late) p.snapshot.forEach((s) => writeControl(s[0], s[1]));\n    // The box stays with the message, and its fields go back, so it is not sent twice by mistake\n    if (m.ok && message && live(p.turn)) (drawn.get(p.turn.box) || []).forEach((s) => writeControl(s[0], s[1]));\n    if (p.msg && (p.turn || !p.late)) setText(p.msg, message);\n    if (m.ok && !(message && p.turn) && answers(p)) {\n      closeBox();\n      letIn();\n    }\n  }\n  /* A good answer closes the box it was pressed in, and the panel beside it when nothing was typed there */\n  const answers = (p) => live(p.turn) || (live(p.panel) && isPanel(p.panel.box) && !isOver(p.panel.box) && !isChanged(p.panel.box));\n\n  /* Render (PL-R9 to PL-R16, PL-R19 to PL-R21): swap the body in place, keep screen, open parts, scroll, focus */\n  function freePress(clickId) {\n    const p = clickId === undefined ? undefined : pending.get(clickId);\n    if (!p) return undefined;\n    pending.delete(clickId);\n    clearTimer(p.timer);\n    p.disabled.forEach((c) => rmAttr(c, 'disabled'));\n    return p;\n  }\n  /* The parsed body is inert; script elements and inline handlers are dropped as well (PL-R15). */\n  function parseBody(html) {\n    const doc = parseHtml(parser, html, 'text/html');\n    const body = bodyOf(doc);\n    list(qsa(body, 'script')).forEach((el) => removeChild(parentOf(el), el));\n    list(qsa(body, '*')).forEach((el) => {\n      list(attributes(el)).map(attrName).forEach((n) => { if (n.slice(0, 2).toLowerCase() === 'on') rmAttr(el, n); });\n    });\n    return list(childNodes(body)).map((n) => adopt(D, n));\n  }\n  function focusKey() {\n    const el = activeOf(D);\n    if (!isEl(el) || el === bodyOf(D)) return null;\n    // Ids shift with new data, so a button that opens a box is found by its text and place (AL-R302)\n    if (hasAttr(el, 'data-vam-open')) {\n      const all = openers();\n      return { texts: all.map(openerText), at: all.indexOf(el) };\n    }\n    const id = attr(el, 'id');\n    const name = attr(el, 'name');\n    return id || name ? { id, name } : null;\n  }\n  const openers = () => list(dQsa(D, '[data-vam-open]'));\n  const openerText = (el) => attr(el, 'aria-label') || textIn(el);\n  function refocus(key) {\n    if (!key) return;\n    if (key.texts) {\n      const all = openers();\n      const at = sameText(key.texts, key.at, all.map(openerText));\n      if (at >= 0) focusEl(all[at], { preventScroll: true });\n      return;\n    }\n    let el = key.id ? byId(D, key.id) : null;\n    if (!el && key.name) el = list(dQsa(D, '[name]')).find((n) => attr(n, 'name') === key.name) || null;\n    if (el) { try { focusEl(el); } catch (e) { /* focus is a courtesy */ } }\n  }\n  function swapBody(nodes) {\n    const body = bodyOf(D);\n    const anchor = parentOf(script) === body ? script : null;\n    const old = list(childNodes(body)).filter((n) => n !== script);\n    const put = (n) => (anchor ? insertBefore(body, n, anchor) : append(body, n));\n    old.forEach((n) => removeChild(body, n));\n    try {\n      nodes.forEach(put);\n    } catch (e) {\n      nodes.forEach((n) => { if (parentOf(n) === body) removeChild(body, n); });\n      old.forEach(put);\n      throw e;\n    }\n  }\n  /* What the person opened (CO-R118 to CO-R121): tabs, sections and toggled parts, noted before a swap\n     and put back after it. A tab set is a group of radio inputs that share a name outside any form (one\n     inside a form is an answer). Ids of tabs shift when the data changes, so labels and places are used. */\n  const textIn = (el) => (el ? textOf(el).trim() : '');\n  function tabSets() {\n    const labels = list(dQsa(D, 'label'));\n    const sets = new Map();\n    list(dQsa(D, 'input[type=\"radio\"][name]')).forEach((radio) => {\n      const name = attr(radio, 'name');\n      if (!name || closest(radio, 'form') || hasAttr(radio, 'data-vam-pick')) return;\n      const id = attr(radio, 'id');\n      const label = (id && labels.find((l) => attr(l, 'for') === id)) || closest(radio, 'label');\n      if (!sets.has(name)) sets.set(name, []);\n      sets.get(name).push({ radio, label: textIn(label) });\n    });\n    return Array.from(sets.values());\n  }\n  /* The place in `now` of item `at` of `was`: the same text, counted among equal texts; -1 when gone. */\n  function sameText(was, at, now) {\n    const nth = was.slice(0, at).filter((t) => t === was[at]).length;\n    const places = now.map((t, i) => (t === was[at] ? i : -1)).filter((i) => i >= 0);\n    return was[at] !== '' && places.length > nth ? places[nth] : -1;\n  }\n  const allDetails = () => list(dQsa(D, 'details')).map((el) => ({ el, text: textIn(qs(el, 'summary')) }));\n  const openTabs = () => tabSets().map((set) => ({ labels: set.map((t) => t.label), at: set.findIndex((t) => checked(t.radio)) }));\n  const openDetails = () => allDetails().map((d) => ({ text: d.text, open: hasAttr(d.el, 'open') }));\n  function hiddenToggles() {\n    const hidden = new Map();\n    list(dQsa(D, '[data-vam-toggle]')).forEach((b) => {\n      const id = attr(b, 'data-vam-toggle');\n      const target = byId(D, id);\n      if (target) hidden.set(id, isHidden(target));\n    });\n    return hidden;\n  }\n  /* The choice of each Filter, by its value only: when that is gone, the new page starts with All (AL-R332) */\n  const picks = () => {\n    const bars = list(dQsa(D, '[role=\"radiogroup\"]')).map((bar) => ({ field: attr(bar, 'aria-label'), all: list(qsa(bar, '[data-vam-pick]')) }));\n    return bars.filter((b) => b.all.length > 0);\n  };\n  const openPicks = () => picks().map((b) => ({ field: b.field, value: b.all.filter(checked).map((r) => attr(r, 'value'))[0] }));\n  function reopenPicks(was) {\n    const now = picks();\n    was.forEach((b, i) => {\n      const at = sameText(was.map((o) => o.field), i, now.map((n) => n.field));\n      const radio = at >= 0 && now[at].all.find((r) => attr(r, 'value') === b.value);\n      if (radio) setChecked(radio, true);\n    });\n  }\n  /* How to put back what the person has open. Each part stands alone: one that cannot be read starts as drawn. */\n  function openParts() {\n    const back = [];\n    [[openTabs, reopenTabs], [openDetails, reopenDetails], [hiddenToggles, reopenToggles], [openPicks, reopenPicks]].forEach(([read, reopen]) => {\n      try {\n        const was = read();\n        back.push(() => reopen(was));\n      } catch (e) { /* keep going */ }\n    });\n    return back;\n  }\n  function reopenTabs(was) {\n    tabSets().forEach((set, i) => {\n      const old = was[i];\n      if (!old || old.at < 0) return;\n      let at = sameText(old.labels, old.at, set.map((t) => t.label));\n      if (at < 0 && set.length === old.labels.length) at = old.at;\n      if (at >= 0) setChecked(set[at].radio, true);\n    });\n  }\n  function reopenDetails(was) {\n    const now = allDetails();\n    const apply = (d, open) => { if (open) setAttr(d.el, 'open', ''); else rmAttr(d.el, 'open'); };\n    const from = was.map((d) => d.text);\n    const to = now.map((d) => d.text);\n    const place = from.map((t, i) => sameText(from, i, to));\n    was.forEach((d, i) => {\n      if (place[i] >= 0) apply(now[place[i]], d.open);\n      else if (was.length === now.length && place.indexOf(i) < 0) apply(now[i], d.open);\n    });\n  }\n  function reopenToggles(was) {\n    list(dQsa(D, '[data-vam-toggle]')).forEach((b) => {\n      const id = attr(b, 'data-vam-toggle');\n      const target = byId(D, id);\n      if (!target || !was.has(id)) return;\n      if (was.get(id)) hide(target);\n      else show(target);\n    });\n  }\n  function render(m) {\n    if (typeof m.body !== 'string' || m.body.length > MAX_BODY || new TextEncoder().encode(m.body).length > MAX_BODY) return;\n    if (m.clickId !== undefined && (typeof m.clickId !== 'string' || !CLICK_ID.test(m.clickId))) return;\n    if (m.message !== undefined && (typeof m.message !== 'string' || m.message.length > MAX_MESSAGE)) return;\n    const p = freePress(m.clickId);\n    if (p && answers(p)) closeBox();\n    held = { m, p };\n    letIn();\n  }\n  function swap(m, p) {\n    const screen = view.screen;\n    const y = scrollY();\n    const focus = focusKey();\n    const reopen = openParts();\n    endLaunch();\n    try {\n      swapBody(parseBody(m.body));\n    } catch (e) {\n      return;\n    }\n    leftOut.clear();\n    // Each step after the swap stands alone: one failing must not skip the rest.\n    const step = (fn) => { try { fn(); } catch (e) { /* keep going */ } };\n    step(readMenu);\n    step(() => {\n      if (!(screen !== null && showScreen(screen))) {\n        const all = screens();\n        view.screen = null;\n        if (all.length > 0) showScreen(attr(all[0], 'data-vam-screen'));\n      }\n    });\n    reopen.forEach(step);\n    step(setUp);\n    step(() => scrollWindow(0, y));\n    step(() => { if (fixed() && view.screen !== screen) sendScroll(scrollY(), SCROLLED_INTERVAL); });\n    step(() => refocus(focus));\n    if (typeof m.message === 'string') {\n      step(() => {\n        const form = p && p.formAction !== null\n          ? list(dQsa(D, 'form[data-vam-action]')).find((f) => attr(f, 'data-vam-action') === p.formAction)\n          : undefined;\n        const box = (form && qs(form, '[data-vam-message]')) || dQs(D, '[data-vam-message]');\n        if (box) setText(box, m.message);\n      });\n    }\n    if (view.mode === 'auto') step(sendSize);\n  }\n\n  /* Print (PP-R40): all screens, details open, print(); then put the page back */\n  let printing = false;\n  function print() {\n    if (printing) return;\n    printing = true;\n    const hiddenScreens = screens().filter(isHidden);\n    const closed = list(dQsa(D, 'details')).filter((d) => !hasAttr(d, 'open'));\n    let timer = 0;\n    const restore = () => {\n      if (!printing) return;\n      printing = false;\n      clearTimer(timer);\n      listenOff();\n      removeClass(classList(root), 'vam-print');\n      hiddenScreens.forEach(hide);\n      closed.forEach((d) => rmAttr(d, 'open'));\n    };\n    const onAfter = () => restore();\n    const listenOff = () => unlisten(W, 'afterprint', onAfter, false);\n    addClass(classList(root), 'vam-print');\n    hiddenScreens.forEach(show);\n    closed.forEach((d) => setAttr(d, 'open', ''));\n    listen(W, 'afterprint', onAfter, false);\n    try {\n      printWindow();\n      timer = setTimer(restore, 5000);\n    } catch (e) {\n      restore();\n    }\n  }\n\n  /* Messages from the app (only from window.parent) */\n  const obj = (v) => !!v && typeof v === 'object';\n  function init(m) {\n    if (view.inited || (m.mode !== 'auto' && m.mode !== 'fixed') || typeof m.readOnly !== 'boolean') return;\n    view.inited = true;\n    view.mode = m.mode;\n    view.readOnly = m.readOnly;\n    const r = m.restore;\n    if (obj(r)) {\n      if (typeof r.screen === 'string') toldScreen = r.screen;\n      // The screen is gone from this version: the app stays at the top of the first one, and says so (AL-R213)\n      if (typeof r.screen === 'string' && !showScreen(r.screen) && fixed()) sendScroll(0, SCROLLED_INTERVAL);\n      else if (typeof r.scrollY === 'number' && r.scrollY >= 0) W.scrollTo(0, r.scrollY);\n    }\n    if (view.mode === 'auto') watchSize();\n    else listen(W, 'scroll', onScroll, false);\n  }\n  function slide(m) {\n    // Whether to send `slide` is the app's call by page kind; the runtime just applies it.\n    if (!Number.isInteger(m.n) || m.n < 1) return;\n    const slides = screens();\n    if (m.n <= slides.length) showScreen(attr(slides[m.n - 1], 'data-vam-screen'));\n  }\n  /* Light or dark, contrast and spacing (AL-R611): the document holds every set of colours, so three marks on <html>\n     are all it takes. A word it does not know: nothing changes. */\n  const LOOK = { mode: ['light', 'dark'], contrast: ['normal', 'high'], spacing: ['normal', 'compact'] };\n  function look(m) {\n    const names = Object.keys(LOOK);\n    if (names.every((name) => LOOK[name].includes(m[name]))) names.forEach((name) => setAttr(root, 'data-vam-' + name, m[name]));\n  }\n  function onMessage(e) {\n    const m = e.data;\n    if (e.source !== PARENT || !obj(m) || m.vam !== 'bridge' || m.v !== 1) return;\n    if (m.type === 'init') init(m);\n    else if (m.type === 'look') look(m);\n    else if (m.type === 'print') print();\n    else if (m.type === 'slide') slide(m);\n    else if (m.type === 'render') render(m);\n    else if (m.type === 'result' && typeof m.clickId === 'string' && typeof m.ok === 'boolean'\n      && (m.message === undefined || (typeof m.message === 'string' && m.message.length <= MAX_MESSAGE))) finishAction(m);\n  }\n\n  /* A button that opens a new chat with its text in the box (TD-R53). The app checks the words. */\n  let asked = -ASK_INTERVAL;\n  function ask(el) {\n    const now = W.performance.now();\n    if (now - asked < ASK_INTERVAL) return;\n    asked = now;\n    const text = attr(el, 'data-vam-ask');\n    send('ask', hasAttr(el, 'data-vam-ask-name') ? { text, name: attr(el, 'data-vam-ask-name') } : { text });\n  }\n\n  /* A press beside a box over the app closes it, unless something was typed. One that began inside is a selection. */\n  let downInside = false;\n  const besideBox = (e) => {\n    if (!live(current) || e.target !== current.box || !isOver(current.box)) return false;\n    const b = rect(current.box);\n    return e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom;\n  };\n  function onDown(e) { downInside = !besideBox(e); }\n  /* A row with a Detail opens where it is pressed, but not on something that has its own use */\n  function pressRow(t) {\n    const row = closest(t, 'button,a,input,select,textarea,label,summary,dialog,[popover]') ? null : closest(t, 'tr,.vam-b-item');\n    const opener = row && qs(row, '[data-vam-open]');\n    if (opener && String(selection()) === '') openBox(opener);\n  }\n\n  /* Events from the page */\n  function onClick(e) {\n    const t = e.target;\n    if (!isEl(t)) return;\n    if (besideBox(e)) {\n      if (!downInside && !isChanged(current.box)) { closeBox(); letIn(); }\n      return;\n    }\n    const el = closest(t, '[data-vam-open],[data-vam-close],[data-vam-go],[data-vam-toggle],button[data-vam-action],[data-vam-href],[data-vam-ask],a[href],th');\n    if (!el) { pressRow(t); return; }\n    if (hasAttr(el, 'data-vam-open')) { preventDefault(e); openBox(el); }\n    else if (hasAttr(el, 'data-vam-close')) { preventDefault(e); closeBox(); letIn(); }\n    else if (hasAttr(el, 'data-vam-go')) { preventDefault(e); goTo(el); }\n    else if (hasAttr(el, 'data-vam-toggle')) { preventDefault(e); toggle(el); }\n    else if (hasAttr(el, 'data-vam-action')) { preventDefault(e); if (!hasAttr(el, 'disabled')) startAction(el, null); }\n    else if (hasAttr(el, 'data-vam-href')) {\n      preventDefault(e);\n      const url = attr(el, 'data-vam-href');\n      if (url && url.length <= MAX_URL) {\n        const now = Date.now();\n        const last = opened.get(url);\n        if (last === undefined || now - last >= OPEN_DEDUPE) {\n          opened.set(url, now);\n          send('open', { url });\n        }\n      }\n      shutMenus();\n    } else if (hasAttr(el, 'data-vam-ask')) {\n      preventDefault(e);\n      if (e.isTrusted === true && !hasAttr(el, 'disabled')) {\n        ask(el);\n        shutMenus();\n        if (turnOf(el)) { closeBox(); letIn(); }\n      }\n    } else if (localName(el) === 'a') {\n      preventDefault(e);\n      if (attr(el, 'href').charAt(0) === '#') hashLink(el);\n    } else if (!closest(el, 'tbody')) {\n      const table = closest(el, '[data-vam-sort]');\n      if (table) sortTable(table, el);\n    }\n  }\n  function onSubmit(e) {\n    const form = e.target;\n    // PP-R76: a blocked form-action would otherwise blank the frame in WebView2. A dialog form\n    // does not navigate and must keep closing its dialog.\n    const sub = e.submitter;\n    const method = ((isEl(sub) && hasAttr(sub, 'formmethod') ? attr(sub, 'formmethod') : isEl(form) ? attr(form, 'method') : '') || '').toLowerCase();\n    if (method !== 'dialog') preventDefault(e);\n    if (isEl(form) && localName(form) === 'form' && hasAttr(form, 'data-vam-action')) {\n      startAction(form, form);\n      shutMenus();\n    }\n  }\n  function onInput(e) {\n    const t = e.target;\n    if (!isEl(t)) return;\n    if (hasAttr(t, 'data-vam-filter')) applyFilter(t);\n    else if (hasAttr(t, 'data-vam-pick')) pick(t);\n    else if (attr(t, 'type') === 'radio') leaveRow(parentOf(t)); // a tab\n  }\n  function onKey(e) {\n    const t = e.target;\n    // The browser closes a box over the app by itself, and a question or a menu first\n    if (e.key === 'Escape' && !e.isComposing && live(current) && popUps().length === 1 && !isOver(current.box)) {\n      closeBox();\n      letIn();\n      return;\n    }\n    if ((e.key === 'Enter' || e.key === ' ') && isEl(t) && localName(t) === 'th' && closest(t, '[data-vam-sort]') && !closest(t, 'tbody')) {\n      preventDefault(e);\n      sortTable(closest(t, '[data-vam-sort]'), t);\n    }\n  }\n\n  /* ready carries the sha256 of this file's own text (PP-R54); without crypto.subtle the app writes it\n     into <meta name=\"vam-runtime\"> and it is echoed. */\n  async function ownHash() {\n    if (subtle && script) {\n      const bytes = new TextEncoder().encode(textOf(script));\n      const digest = new Uint8Array(await subtle.digest('SHA-256', bytes));\n      return list(digest).map((b) => b.toString(16).padStart(2, '0')).join('');\n    }\n    const meta = dQs(D, 'meta[name=\"vam-runtime\"]');\n    return meta ? attr(meta, 'content') || '' : '';\n  }\n\n  /* Boot set-up of the body's nodes, run again after a `render` (PL-R11) */\n  function setUp() {\n    list(dQsa(D, '[data-vam-pick]')).forEach(pick);\n    list(dQsa(D, '[data-vam-toggle]')).forEach(syncToggle);\n    list(dQsa(D, '[data-vam-sort] th')).forEach((th) => { if (!closest(th, 'tbody')) setAttr(th, 'tabindex', '0'); });\n  }\n\n  listen(W, 'message', onMessage, false);\n  listen(D, 'click', onClick, true);\n  listen(D, 'submit', onSubmit, true);\n  listen(D, 'input', onInput, true);\n  listen(D, 'keydown', onKey, true);\n  listen(D, 'pointerdown', onDown, true);\n  listen(D, 'toggle', onToggle, true);\n  listen(D, 'close', onToggle, true);\n  if (beside.addEventListener) listen(beside, 'change', onWidth, false);\n  const all = screens();\n  readMenu();\n  if (all.length > 0) showScreen(attr(all[0], 'data-vam-screen'));\n  setUp();\n  if (hasAttr(root, 'data-vam-launch')) setTimer(endLaunch, LAUNCH_TIME);\n  ownHash().then((runtime) => { if (typeof runtime === 'string' && HASH.test(runtime)) send('ready', { runtime }); }, () => {});\n})();\n";
//#endregion
//#region src/pageframe/spec/base.css?raw
var base_default = "/* VAM page base sheet. The app puts the theme variables (`:root { --vam-brand: ...; }`, names in the\n * theme table) in `vam.base` before this file, and sets `data-vam-locked=\"logo brand\"` on <html> from\n * the theme's `locked` list. Page CSS is unlayered, so it beats `vam.base` but never `vam.locked`\n * (important declarations in an earlier layer win). The fallbacks below are the VAM default theme. */\n@layer vam.locked, vam.base;\n\n@layer vam.base {\n  *, *::before, *::after { box-sizing: border-box; }\n  [hidden] { display: none !important; }\n  html { -webkit-text-size-adjust: 100%; }\n  body {\n    margin: 0;\n    padding: var(--vam-space-m, 16px);\n    color: var(--vam-text, #1a1d21);\n    background: var(--vam-surface, #ffffff);\n    font-family: var(--vam-font-body, \"Hanken Grotesk\"), system-ui, sans-serif;\n    font-size: 16px;\n    line-height: 1.5;\n  }\n  h1, h2, h3, h4, h5, h6 { font-family: var(--vam-font-heading, \"Hanken Grotesk\"), system-ui, sans-serif; line-height: 1.25; }\n  code, kbd, pre, samp { font-family: var(--vam-font-mono, \"IBM Plex Mono\"), ui-monospace, monospace; }\n  small, .vam-muted { color: var(--vam-muted, #5b6470); }\n  hr { border: 0; border-top: 1px solid var(--vam-border, #e3e6ea); }\n  img, svg, video { max-width: 100%; height: auto; }\n  table { border-collapse: collapse; }\n  th, td { padding: var(--vam-space-s, 8px); border-bottom: 1px solid var(--vam-border, #e3e6ea); text-align: left; }\n  [data-vam-sort] th:not(tbody th) { cursor: pointer; }\n  [data-vam-message] { color: var(--vam-danger, #cf222e); }\n  a, a[data-vam-href] { color: var(--vam-link, var(--vam-brand, #1f6feb)); cursor: pointer; text-decoration: underline; }\n  button, input[type=\"button\"], input[type=\"submit\"] {\n    padding: calc(var(--vam-space-s, 8px) / 2) var(--vam-space-m, 16px);\n    border: 0;\n    border-radius: var(--vam-radius, 8px);\n    background: var(--vam-brand, #1f6feb);\n    color: var(--vam-brand-text, #ffffff);\n    font: inherit;\n    cursor: pointer;\n  }\n  button:disabled, input:disabled { opacity: 0.6; cursor: default; }\n  .vam-accent { color: var(--vam-link, var(--vam-brand, #1f6feb)); }\n  img[data-vam-logo] { display: block; max-height: 48px; width: auto; object-fit: contain; }\n  :where(.vam-surface-alt) { background: var(--vam-surface-alt, #f6f7f9); }\n  @media print {\n    body { padding: 0; }\n    .vam-print [data-vam-screen] { break-inside: avoid; }\n  }\n}\n\n/* Locked items: only when the theme's `locked` list names them. The brand is forced on every button but the\n * quiet and the red ones of Blocks (AL-R140). */\n@layer vam.locked {\n  :root[data-vam-locked~=\"brand\"] a,\n  :root[data-vam-locked~=\"brand\"] a[data-vam-href],\n  :root[data-vam-locked~=\"brand\"] .vam-accent { color: var(--vam-link, var(--vam-brand, #1f6feb)) !important; }\n  :root[data-vam-locked~=\"brand\"] button:not(.vam-b-btn[data-tone=\"neutral\"], .vam-b-btn[data-tone=\"danger\"]),\n  :root[data-vam-locked~=\"brand\"] input[type=\"button\"],\n  :root[data-vam-locked~=\"brand\"] input[type=\"submit\"] {\n    background: var(--vam-brand, #1f6feb) !important;\n    color: var(--vam-brand-text, #ffffff) !important;\n  }\n  :root[data-vam-locked~=\"logo\"] img[data-vam-logo] {\n    display: block !important;\n    visibility: visible !important;\n    opacity: 1 !important;\n    max-height: 48px !important;\n    width: auto !important;\n    object-fit: contain !important;\n  }\n}\n";
//#endregion
//#region src/pageframe/sha256.ts
/**
* SHA-256 in plain TypeScript. `crypto.subtle` is missing on a page served over plain http (a node
* on a LAN address), and the frame CSP needs the runtime's hash there too, so the app hashes the
* vendored runtime itself. Small input (one file), computed once.
*/
var K = new Uint32Array([
	1116352408,
	1899447441,
	3049323471,
	3921009573,
	961987163,
	1508970993,
	2453635748,
	2870763221,
	3624381080,
	310598401,
	607225278,
	1426881987,
	1925078388,
	2162078206,
	2614888103,
	3248222580,
	3835390401,
	4022224774,
	264347078,
	604807628,
	770255983,
	1249150122,
	1555081692,
	1996064986,
	2554220882,
	2821834349,
	2952996808,
	3210313671,
	3336571891,
	3584528711,
	113926993,
	338241895,
	666307205,
	773529912,
	1294757372,
	1396182291,
	1695183700,
	1986661051,
	2177026350,
	2456956037,
	2730485921,
	2820302411,
	3259730800,
	3345764771,
	3516065817,
	3600352804,
	4094571909,
	275423344,
	430227734,
	506948616,
	659060556,
	883997877,
	958139571,
	1322822218,
	1537002063,
	1747873779,
	1955562222,
	2024104815,
	2227730452,
	2361852424,
	2428436474,
	2756734187,
	3204031479,
	3329325298
]);
var rotr = (x, n) => x >>> n | x << 32 - n;
/** The SHA-256 digest of `data` (32 bytes). */
function sha256(data) {
	const h = new Uint32Array([
		1779033703,
		3144134277,
		1013904242,
		2773480762,
		1359893119,
		2600822924,
		528734635,
		1541459225
	]);
	const padded = new Uint8Array(data.length + 9 + 63 >> 6 << 6);
	padded.set(data);
	padded[data.length] = 128;
	const view = new DataView(padded.buffer);
	view.setUint32(padded.length - 8, Math.floor(data.length * 8 / 4294967296));
	view.setUint32(padded.length - 4, data.length * 8 >>> 0);
	const w = /* @__PURE__ */ new Uint32Array(64);
	for (let off = 0; off < padded.length; off += 64) {
		for (let i = 0; i < 16; i++) w[i] = view.getUint32(off + i * 4);
		for (let i = 16; i < 64; i++) {
			const s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ w[i - 15] >>> 3;
			const s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ w[i - 2] >>> 10;
			w[i] = w[i - 16] + s0 + w[i - 7] + s1 | 0;
		}
		let [a, b, c, d, e, f, g, hh] = h;
		for (let i = 0; i < 64; i++) {
			const t1 = hh + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + (e & f ^ ~e & g) + K[i] + w[i] | 0;
			const t2 = (rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + (a & b ^ a & c ^ b & c) | 0;
			hh = g;
			g = f;
			f = e;
			e = d + t1 | 0;
			d = c;
			c = b;
			b = a;
			a = t1 + t2 | 0;
		}
		h[0] += a;
		h[1] += b;
		h[2] += c;
		h[3] += d;
		h[4] += e;
		h[5] += f;
		h[6] += g;
		h[7] += hh;
	}
	const out = /* @__PURE__ */ new Uint8Array(32);
	const ov = new DataView(out.buffer);
	for (let i = 0; i < 8; i++) ov.setUint32(i * 4, h[i]);
	return out;
}
var toHex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
function toBase64(bytes) {
	let s = "";
	for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
	return btoa(s);
}
//#endregion
//#region src/pageframe/runtimeAsset.ts
var cached;
/** The vendored runtime with its hashes, computed once. */
function getRuntime() {
	if (!cached) {
		const digest = sha256(new TextEncoder().encode(runtime_default));
		cached = {
			source: runtime_default,
			hex: toHex(digest),
			cspHash: `sha256-${toBase64(digest)}`
		};
	}
	return cached;
}
/** The vendored `base.css`, which declares its own layers. */
var BASE_CSS = base_default;
//#endregion
//#region src/pageframe/frameDocument.ts
var LIGHT_LOOK = {
	mode: "light",
	contrast: "normal",
	spacing: "normal"
};
var HEX = /^#[0-9A-Fa-f]{6}$/;
var LENGTH = /^[0-9]{1,3}(\.[0-9]{1,3})?(px|rem|em)$/;
var WEIGHT = /^[1-9]00( [1-9]00)?$/;
var LANG = /^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8}){0,3}$/;
var LOGO_URL = /^data:image\/(png|jpeg|webp|gif|avif|svg\+xml);base64,[A-Za-z0-9+/]+={0,2}$/;
var ASSET_URL = /^(data:image\/[a-z0-9.+-]+;base64,[A-Za-z0-9+/]+={0,2}|blob:[A-Za-z0-9:/._-]+)$/;
var COLOR_TOKENS = [
	"brand",
	"brandText",
	"surface",
	"surfaceAlt",
	"text",
	"muted",
	"border",
	"success",
	"warning",
	"danger",
	"info"
];
var FONT_TOKENS = [
	"fontBody",
	"fontHeading",
	"fontMono"
];
var LENGTH_TOKENS = [
	"radius",
	"spaceS",
	"spaceM",
	"spaceL"
];
var LOCKABLE = ["logo", "brand"];
/** A theme logo that is safe to put in an `src`, or undefined. */
function safeLogo(logo) {
	return typeof logo === "string" && logo.length <= 131072 && LOGO_URL.test(logo) ? logo : void 0;
}
/** Escapes text for element content and double-quoted attribute values. */
function escapeHtml(s) {
	return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}
var kebab = (name) => name.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
/** `--vam-*` declarations for the tokens of `names` that pass their check, in that order. */
function themeVariables(theme, names) {
	const tokens = theme.tokens && typeof theme.tokens === "object" ? theme.tokens : {};
	const out = [];
	for (const name of names) {
		const v = tokens[name];
		if (typeof v !== "string") continue;
		if (!(COLOR_TOKENS.includes(name) ? HEX.test(v) : FONT_TOKENS.includes(name) ? isSafeFamily(v) : LENGTH.test(v))) continue;
		out.push(`--vam-${kebab(name)}:${FONT_TOKENS.includes(name) ? `"${v}"` : v};`);
	}
	return out.join("");
}
function lockedItems(theme) {
	const list = Array.isArray(theme.locked) ? theme.locked : [];
	return LOCKABLE.filter((x) => list.includes(x));
}
var DARK_SHADOW = "0 1px 2px rgb(0 0 0 / 0.4)";
/** The declarations of a set of colours. Without a `shadow` the style's own stays. */
function setVariables({ chart, ...colours }, dark, shadow = dark ? DARK_SHADOW : void 0) {
	const out = Object.entries(colours).map(([name, c]) => `--vam-${kebab(name)}:${c};`);
	chart.forEach((c, i) => out.push(`--vam-chart-${i + 1}:${c};`));
	return `${out.join("")}${shadow ? `--vam-shadow:${shadow};` : ""}color-scheme:${dark ? "dark" : "light"};`;
}
/** The times of hover, press and boxes that open (AL-R715). Without the field they are normal. */
var motionOf = ({ motion }) => motion === "calm" ? "--vam-motion:1.5;" : motion === "none" ? "--vam-motion:0;" : "";
var COMPACT = ":root[data-vam-spacing=compact]";
/** 5/8 of the saved spaces, each in its own unit. A plain button takes its size from them in `base.css`, and keeps it (AL-R632). */
function compactRules(theme) {
	const space = (name) => {
		const saved = theme.tokens?.[name];
		return typeof saved === "string" && LENGTH.test(saved) ? saved : DEFAULT_PAGE_THEME.tokens[name];
	};
	return `${COMPACT}{${[
		"spaceS",
		"spaceM",
		"spaceL"
	].map((name) => {
		const v = space(name);
		return `--vam-${kebab(name)}:${Number((parseFloat(v) * .625).toFixed(4))}${v.replace(/^[0-9.]+/, "")};`;
	}).join("")}}${COMPACT} :is(button,input[type=button],input[type=submit]){padding:calc(${space("spaceS")} / 2) ${space("spaceM")};}`;
}
var DARK = "[data-vam-mode=dark]";
var HIGH = "[data-vam-contrast=high]";
/** The light panel under an agent's own HTML in a dark page: 8 px larger on each side, and it moves nothing (AL-R621). */
var PANEL = "background:var(--vam-surface);color:var(--vam-text);box-shadow:0 0 0 8px var(--vam-surface);border-radius:1px;";
/** The small look under 300 px has its own spaces. */
var NOT_SMALL = "@media screen and (min-width:299.99px)";
/** An app with a menu in the company colour. `data-vam-menu` is never on a widget or on the print form. */
var MENU = ":root[data-vam-menu]:not([data-vam-contrast=high])";
/** What stands on that colour: the menu, and the title beside or above it. */
var ON_MENU = ":is(.vam-b-nav,.vam-b-shell>.vam-b-head)";
/** A box or a question that opens from the title has the normal colours again (AL-R714). */
var OVER_MENU = ".vam-b-shell>.vam-b-head :is(dialog,[popover])";
/** The title part of a page drawn from Blocks, with or without a menu. */
var HEAD = "main.vam-b-page > .vam-b-head, main.vam-b-page > .vam-b-shell > .vam-b-head";
var APP_LOGO = "data-vam-app-logo";
/**
* The logo in it, 24 px high, on a small light panel in dark and on a coloured menu (AL-R720). It stands with the
* locked items, so the style of an app can't change it.
*/
var LOGO_RULES = `img[${APP_LOGO}]{display:block !important;box-sizing:content-box !important;align-self:flex-start !important;flex:none !important;width:auto !important;max-width:160px !important;height:24px !important;max-height:none !important;margin:0 0 6px !important;padding:0 !important;object-fit:contain !important;object-position:left !important;}@media not print{:is(:root${DARK},${MENU}) img[${APP_LOGO}]{padding:4px 6px !important;border-radius:4px !important;background:#fff !important;}}`;
/** The coloured menu of Bold, for screens (AL-R713, R714). Text, buttons, links and badges on it are of two colours only. */
function menuTheme(brand, light, dark, lock) {
	const { menu, text, quiet, marked, line } = menuColours(brand);
	const on = {
		menu,
		"menu-text": text,
		surface: menu,
		raised: menu,
		"surface-alt": marked,
		text,
		muted: quiet,
		border: line,
		link: text,
		brand: text,
		"brand-text": menu,
		success: text,
		warning: text,
		danger: text,
		info: text
	};
	const over = `${MENU} ${OVER_MENU}`;
	const overDark = `${MENU}${DARK} ${OVER_MENU}`;
	return {
		base: `${MENU} ${ON_MENU}{${Object.entries(on).map(([name, c]) => `--vam-${name}:${c};`).join("")}}${over}{${setVariables(light, false)}}${overDark}{${setVariables(dark, true)}}`,
		locked: lock(`${MENU.slice(5)} ${ON_MENU}`, {
			brand: text,
			link: text
		}) + lock(over.slice(5), light) + lock(overDark.slice(5), dark)
	};
}
/**
* The theme of a page drawn from Blocks: what goes in `vam.base` and in `vam.locked`. On paper only the light set
* counts, so all the others are for screens; the print form has no other (AL-R623).
*/
function blocksTheme(theme, print) {
	const look = lookOf(theme);
	const sets = pageColours(theme.tokens, look);
	const light = sets["light normal"];
	const rest = themeVariables(theme, [...FONT_TOKENS, ...LENGTH_TOKENS]) + (look ? `--vam-radius:${look.radius};` : "") + motionOf(theme);
	const high = look && "none";
	const dark = look?.flat ? "none" : void 0;
	const LOCK = ":root[data-vam-locked~=\"brand\"]";
	const lock = (at, c) => `${LOCK}${at},${LOCK}${at} *{--vam-brand:${c.brand} !important;--vam-link:${c.link} !important;}`;
	const base = `:root{${setVariables(light, false, look?.shadow)}${rest}}`;
	if (print) return {
		base,
		locked: lock("", light)
	};
	const screen = [
		`:root${HIGH}{${setVariables(sets["light high"], false, high)}}`,
		`:root${DARK}{${setVariables(sets["dark normal"], true, dark)}}`,
		`:root${DARK}${HIGH}{${setVariables(sets["dark high"], true, high)}}`,
		`:root${DARK} .vam-b-html{${setVariables(light, false)}${PANEL}}`,
		`:root${DARK}${HIGH} .vam-b-html{${setVariables(sets["light high"], false)}}`
	];
	const locks = [
		lock(HIGH, sets["light high"]),
		lock(DARK, sets["dark normal"]),
		lock(`${DARK}${HIGH}`, sets["dark high"]),
		lock(`${DARK} .vam-b-html`, light),
		lock(`${DARK}${HIGH} .vam-b-html`, sets["light high"])
	];
	if (look?.noLines) screen.push(`:root:not([data-vam-widget],${HIGH}){--vam-line:0px;}`);
	if (look?.colouredMenu) {
		const menu = menuTheme(light.brand, light, sets["dark normal"], lock);
		screen.push(menu.base);
		locks.push(menu.locked);
	}
	return {
		base: `${base}@media not print{${screen.join("")}}${NOT_SMALL}{${compactRules(theme)}}`,
		locked: `${lock("", light)}@media not print{${locks.join("")}}`
	};
}
/** Any other page has the saved theme as it is (AL-R620). The lock holds the link colour too, which `base.css` reads first. */
function plainTheme(theme) {
	const brand = theme.tokens?.brand;
	const lock = (name) => `:root[data-vam-locked~="brand"]{--vam-${name}:${brand} !important;}:root[data-vam-locked~="brand"] *{--vam-${name}:${brand} !important;}`;
	return {
		base: `:root{${themeVariables(theme, [
			...COLOR_TOKENS,
			...FONT_TOKENS,
			...LENGTH_TOKENS
		])}}`,
		locked: typeof brand === "string" && HEX.test(brand) ? lock("brand") + lock("link") : ""
	};
}
var fontFaceRule = (f) => `@font-face{font-family:"${f.family}";font-style:${f.style};font-weight:${f.weight};font-display:swap;src:url(data:font/woff2;base64,${toBase64(f.bytes)}) format("woff2");}`;
var isWoff2 = (b) => b.length >= 4 && b[0] === 119 && b[1] === 79 && b[2] === 70 && b[3] === 50;
/** `@font-face` rules for the fonts the page names (PP-R67) and, for a Blocks page, the theme's (AL-R130), as `data:` URLs. */
function fontFaces(page, theme, fonts) {
	const allowed = allowedFamilies(page, theme);
	return fonts.filter((f) => allowed.has(f.family) && (f.style === "normal" || f.style === "italic") && WEIGHT.test(f.weight) && isWoff2(f.bytes)).map(fontFaceRule).join("");
}
/** Keeps page CSS from closing its own `<style>` element. */
var inStyle = (css) => css.replace(/<(\/?style)/gi, "<\\$1").replace(/<!--/g, "<\\!--");
function frameCsp(scriptSrc) {
	return [
		"default-src 'none'",
		"style-src 'unsafe-inline'",
		"img-src data: blob:",
		"font-src data:",
		`script-src ${scriptSrc}`,
		"connect-src 'none'",
		"form-action 'none'",
		"base-uri 'none'",
		"frame-src 'none'",
		"object-src 'none'"
	].join("; ");
}
/**
* Switches off exactly the controls that press (DS-R517): the buttons with an action, and the submit controls of
* a form with one. A form without a submit control would still send on Enter, so it gets a hidden one, switched
* off: a form whose default button is off is not sent. Page markup can shadow a form's own properties, so
* attributes and children go through the prototypes.
*/
function switchOffPresses(doc) {
	const { hasAttribute, prepend } = Element.prototype;
	doc.querySelectorAll("button[data-vam-action]").forEach((b) => b.setAttribute("disabled", ""));
	const sending = /* @__PURE__ */ new Set();
	doc.querySelectorAll("button, input").forEach((control) => {
		const form = control.form;
		if (!form || !hasAttribute.call(form, "data-vam-action") || !["submit", "image"].includes(control.type)) return;
		control.setAttribute("disabled", "");
		sending.add(form);
	});
	doc.querySelectorAll("form[data-vam-action]").forEach((form) => {
		if (sending.has(form)) return;
		const off = doc.createElement("button");
		for (const name of [
			"type",
			"disabled",
			"hidden"
		]) off.setAttribute(name, name === "type" ? "submit" : "");
		prepend.call(form, off);
	});
}
/**
* Fills `img[data-vam-logo]` from the theme (PP-R41) and points asset paths at their URLs. The body
* always goes through the HTML parser and back out: an unclosed `<textarea>`, `<title>` or `<!--`
* is closed by the serialiser, so it cannot swallow the runtime script that follows the body.
*/
/**
* The body as a frame build puts it in the document (not the print form): what the app sends in a
* bridge `render` (PL-R37), so a swapped body gets the same logo and asset URLs as a rebuilt one.
*/
function prepareFrameBody(page, logo, assetUrls, pressesOff = false, asksOff = false, appLogo = false) {
	return prepareBody(page, logo, assetUrls, false, pressesOff, asksOff, appLogo);
}
function prepareBody(page, logo, assetUrls, print = false, pressesOff = false, asksOff = false, appLogo = false) {
	const body = typeof page.body === "string" ? page.body : "";
	const assets = Object.entries(assetUrls).filter(([path, url]) => ASSET_URL.test(url) && page.assets?.some((a) => a.path === path));
	const doc = new DOMParser().parseFromString(`<!doctype html><body>${body}</body>`, "text/html");
	if (logo) doc.querySelectorAll("img[data-vam-logo]").forEach((img) => img.setAttribute("src", logo));
	const head = logo && appLogo ? doc.querySelector(HEAD) : null;
	if (logo && head) {
		const img = doc.createElement("img");
		for (const [name, value] of [
			[APP_LOGO, ""],
			["alt", ""],
			["src", logo]
		]) img.setAttribute(name, value);
		head.prepend(img);
	}
	for (const [path, url] of assets) doc.querySelectorAll("[src]").forEach((el) => {
		if (el.getAttribute("src") === path) el.setAttribute("src", url);
	});
	if (pressesOff) switchOffPresses(doc);
	if (asksOff) doc.querySelectorAll("[data-vam-ask]").forEach((b) => b.setAttribute("disabled", ""));
	if (print) {
		doc.querySelectorAll("[data-vam-screen]").forEach((el) => el.removeAttribute("hidden"));
		doc.querySelectorAll("details").forEach((el) => el.setAttribute("open", ""));
	}
	return doc.body.innerHTML;
}
function prepareCss(page, assetUrls) {
	let css = typeof page.css === "string" ? page.css : "";
	for (const [path, url] of Object.entries(assetUrls)) {
		if (!ASSET_URL.test(url) || !page.assets?.some((a) => a.path === path)) continue;
		for (const form of [
			`url(${path})`,
			`url("${path}")`,
			`url('${path}')`
		]) css = css.split(form).join(`url("${url}")`);
	}
	return css;
}
function buildFrameDocument(page, theme, fonts, opts = {}) {
	const print = opts.mode === "print";
	const tile = opts.mode === "tile";
	const noRuntime = tile || print || opts.mode === "preview";
	const widget = tile || opts.widget === true && !print;
	const launch = opts.launch === true && !noRuntime && !widget && theme.motion !== "none";
	const runtime = getRuntime();
	const locked = lockedItems(theme);
	const logo = safeLogo(theme.logo);
	const lang = typeof page.lang === "string" && LANG.test(page.lang) ? page.lang : void 0;
	const csp = frameCsp(noRuntime ? "'none'" : `'${opts.cspRuntimeHash ?? runtime.cspHash}'`);
	const blocks = isBlocksPage(page);
	const colours = blocks ? blocksTheme(theme, print) : plainTheme(theme);
	const look = blocks && !print ? opts.look ?? LIGHT_LOOK : void 0;
	const menu = blocks && !print && !widget && lookOf(theme)?.colouredMenu;
	const marks = look ? ` data-vam-mode="${look.mode}" data-vam-contrast="${look.contrast}" data-vam-spacing="${look.spacing}"` : "";
	const assetUrls = opts.assetUrls ?? {};
	const head = [
		`<meta http-equiv="Content-Security-Policy" content="${escapeHtml(csp)}">`,
		`<meta charset="utf-8">`,
		`<meta name="viewport" content="width=device-width, initial-scale=1">`,
		noRuntime ? "" : `<meta name="vam-runtime" content="${runtime.hex}">`,
		`<title>${escapeHtml(String(page.title ?? ""))}</title>`,
		`<style>${fontFaces(page, theme, fonts)}</style>`,
		`<style>@layer vam.locked, vam.base;@layer vam.base{${colours.base}}\n${BASE_CSS}\n@layer vam.locked{${locked.includes("brand") ? colours.locked : ""}${logo && opts.appLogo ? LOGO_RULES : ""}}</style>`,
		`<style>${inStyle(prepareCss(page, assetUrls))}</style>`
	].join("\n");
	const script = noRuntime ? "" : `<script>${runtime.source}<\/script>`;
	return `<!doctype html>\n<html${lang ? ` lang="${escapeHtml(lang)}"` : ""}${locked.length ? ` data-vam-locked="${locked.join(" ")}"` : ""}${widget ? " data-vam-widget" : ""}${launch ? " data-vam-launch" : ""}${marks}${menu ? " data-vam-menu" : ""}${print ? ` class="vam-print"` : ""}>\n<head>\n${head}\n</head>\n<body>${prepareBody(page, logo, assetUrls, print, opts.pressesOff, opts.asksOff, opts.appLogo)}${script}</body>\n</html>`;
}
//#endregion
export { DEFAULT_PAGE_THEME, buildFrameDocument, prepareFrameBody };
