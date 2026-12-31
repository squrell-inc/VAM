/* VAM page runtime, bridge v1 (design 4.3 and 4.4). ES2020, no build step, inline in the frame.
 *
 * The page is untrusted HTML: it can give any element any `id` or `name`, so this file never reads
 * `form.elements`, `form.action`, `document.body`, `document.currentScript` or any other property
 * that page markup can shadow by `id` or `name`, and it reaches no global except through `window`.
 * Everything it needs is captured once, at boot, from `window` and the prototypes, and used with
 * `call` semantics so a clobbering `<input name="querySelectorAll">` does nothing.
 * It reads only `data-vam-*` attributes and ids named by them.
 */
(function () {
  'use strict';
  const W = window;
  const D = W.document;
  const { Element, Node, Document, Event, EventTarget, FormData, TextEncoder, ResizeObserver, JSON, Math, Array, Object, Map, WeakMap, Number, Date,
    Set, WeakSet, String, HTMLTableCellElement, HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement, HTMLElement, HTMLDialogElement, HTMLFormElement, DOMTokenList,
    DOMParser } = W;
  const PARENT = W.parent;
  const setTimer = W.setTimeout.bind(W);
  const clearTimer = W.clearTimeout.bind(W);
  const subtle = W.crypto && W.crypto.subtle;
  const randomBytes = (n) => W.crypto.getRandomValues(new W.Uint8Array(n));
  const uuid = () => {
    if (W.crypto.randomUUID) return W.crypto.randomUUID();
    const b = randomBytes(16);
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    const h = Array.prototype.map.call(b, (x) => (x + 256).toString(16).slice(1)).join('');
    return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
  };
  const printWindow = W.print.bind(W);
  const scrollWindow = W.scrollTo.bind(W);
  const selection = W.getSelection.bind(W);
  const beside = W.matchMedia ? W.matchMedia('(min-width: 1000px)') : { matches: false };

  const uncurry = Function.prototype.bind.bind(Function.prototype.call);
  const get = (proto, name) => uncurry(Object.getOwnPropertyDescriptor(proto, name).get);
  const set = (proto, name) => uncurry(Object.getOwnPropertyDescriptor(proto, name).set);
  const getAttr = uncurry(Element.prototype.getAttribute);
  const setAttr = uncurry(Element.prototype.setAttribute);
  const rmAttr = uncurry(Element.prototype.removeAttribute);
  const hasAttr = uncurry(Element.prototype.hasAttribute);
  const closest = uncurry(Element.prototype.closest);
  const qsa = uncurry(Element.prototype.querySelectorAll);
  const qs = uncurry(Element.prototype.querySelector);
  const rect = uncurry(Element.prototype.getBoundingClientRect);
  const scrollTo = uncurry(Element.prototype.scrollIntoView);
  const append = uncurry(Node.prototype.appendChild);
  const insertBefore = uncurry(Node.prototype.insertBefore);
  const removeChild = uncurry(Node.prototype.removeChild);
  const childNodes = get(Node.prototype, 'childNodes');
  const parentOf = get(Node.prototype, 'parentNode');
  const adopt = uncurry(Document.prototype.adoptNode);
  const bodyOf = get(Document.prototype, 'body');
  const activeOf = get(Document.prototype, 'activeElement');
  const attributes = get(Element.prototype, 'attributes');
  const attrName = get(W.Attr.prototype, 'name');
  const focusEl = uncurry(HTMLElement.prototype.focus);
  const hidePopover = HTMLElement.prototype.hidePopover ? uncurry(HTMLElement.prototype.hidePopover) : () => {};
  const showPopover = HTMLElement.prototype.showPopover ? uncurry(HTMLElement.prototype.showPopover) : null;
  const showModal = HTMLDialogElement ? uncurry(HTMLDialogElement.prototype.showModal) : null;
  const closeModal = HTMLDialogElement ? uncurry(HTMLDialogElement.prototype.close) : null;
  const reportValidity = uncurry(HTMLFormElement.prototype.reportValidity);
  const visible = Element.prototype.checkVisibility ? uncurry(Element.prototype.checkVisibility) : (el) => rect(el).height > 0;
  const matches = uncurry(Element.prototype.matches);
  const contains = uncurry(Node.prototype.contains);
  const before = get(Element.prototype, 'previousElementSibling');
  const newElement = uncurry(Document.prototype.createElement);
  const copyOf = uncurry(Node.prototype.cloneNode);
  const parser = new DOMParser();
  const parseHtml = uncurry(DOMParser.prototype.parseFromString);
  const dQsa = uncurry(Document.prototype.querySelectorAll);
  const dQs = uncurry(Document.prototype.querySelector);
  const byId = uncurry(Document.prototype.getElementById);
  const preventDefault = uncurry(Event.prototype.preventDefault);
  const listen = uncurry(EventTarget.prototype.addEventListener);
  const unlisten = uncurry(EventTarget.prototype.removeEventListener);
  const nodeType = get(Node.prototype, 'nodeType');
  const textOf = get(Node.prototype, 'textContent');
  const setText = set(Node.prototype, 'textContent');
  const children = get(Element.prototype, 'children');
  const localName = get(Element.prototype, 'localName');
  const classList = get(Element.prototype, 'classList');
  const addClass = uncurry(DOMTokenList.prototype.add);
  const removeClass = uncurry(DOMTokenList.prototype.remove);
  const cellIndex = get(HTMLTableCellElement.prototype, 'cellIndex');
  const root = get(Document.prototype, 'documentElement')(D);
  const script = get(Document.prototype, 'currentScript')(D);
  const slice = uncurry(Array.prototype.slice);
  const list = (nodes) => slice(nodes);
  const isEl = (n) => !!n && nodeType(n) === 1;
  const inputValue = get(HTMLInputElement.prototype, 'value');
  const setInputValue = set(HTMLInputElement.prototype, 'value');
  const checked = get(HTMLInputElement.prototype, 'checked');
  const setChecked = set(HTMLInputElement.prototype, 'checked');
  const areaValue = get(HTMLTextAreaElement.prototype, 'value');
  const setAreaValue = set(HTMLTextAreaElement.prototype, 'value');
  const selectValue = get(HTMLSelectElement.prototype, 'value');
  const setSelectValue = set(HTMLSelectElement.prototype, 'value');
  const optionValue = get(W.HTMLOptionElement.prototype, 'value');
  const optionDrawn = get(W.HTMLOptionElement.prototype, 'defaultSelected');
  const inputType = get(HTMLInputElement.prototype, 'type');
  const inputDrawn = get(HTMLInputElement.prototype, 'defaultValue');
  const checkedDrawn = get(HTMLInputElement.prototype, 'defaultChecked');
  const areaDrawn = get(HTMLTextAreaElement.prototype, 'defaultValue');
  const caretOf = (proto) => [get(proto, 'selectionStart'), get(proto, 'selectionEnd'), uncurry(proto.setSelectionRange)];
  const carets = { input: caretOf(HTMLInputElement.prototype), textarea: caretOf(HTMLTextAreaElement.prototype) };

  const MIN_HEIGHT = 40;
  const MAX_HEIGHT = 20000;
  const MAX_VALUES_BYTES = 16384;
  const MAX_URL = 2048;
  const MAX_MESSAGE = 1024;
  const MAX_BODY = 1048576; // render: 1 MiB of UTF-8
  const CLICK_ID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;
  const SIZE_INTERVAL = 34; // 30 per second
  const SCROLL_INTERVAL = 100; // 10 per second
  // In fixed mode the person scrolls for minutes. The app drops what is over 10 per second as it reads it, and stops
  // a page after 100 drops, so a slower rate leaves room for an app that is busy for a second (AL-R125).
  const SCROLLED_INTERVAL = 250;
  const OPEN_DEDUPE = 400; // a double click on the same url sends one open
  const ASK_INTERVAL = 1100; // 1 per second; a little more, so the app never counts two as too fast
  const ACTION_TIMEOUT = 30000;
  const LAUNCH_TIME = 1000;
  const OPENING_TIME = 2000;
  const HASH = /^[0-9a-f]{64}$/;

  const view = { mode: 'fixed', readOnly: false, screen: null, inited: false, menu: false };
  const pending = new Map();
  const sorts = new WeakMap();

  function send(type, fields) {
    const message = Object.assign({ vam: 'bridge', v: 1, type }, fields);
    PARENT.postMessage(message, '*');
  }
  const attr = (el, name) => getAttr(el, name);
  const hide = (el) => setAttr(el, 'hidden', '');
  const show = (el) => rmAttr(el, 'hidden');
  const isHidden = (el) => hasAttr(el, 'hidden');
  const scrollY = () => Math.max(0, Math.round(Number(W.scrollY) || 0));

  /* Screens (PP-R13) */
  const screens = () => list(dQsa(D, '[data-vam-screen]'));
  function showScreen(name) {
    const all = screens();
    if (!all.some((s) => attr(s, 'data-vam-screen') === name)) return false;
    all.forEach((s) => (attr(s, 'data-vam-screen') === name ? show(s) : hide(s)));
    view.screen = name;
    if (view.menu && fixed()) {
      list(dQsa(D, '[data-vam-go]')).forEach((el) => {
        if (attr(el, 'data-vam-go') === name) setAttr(el, 'aria-current', 'page');
        else if (attr(el, 'aria-current') === 'page') rmAttr(el, 'aria-current');
      });
    }
    return true;
  }
  /* A page that marks one of its `data-vam-go` items has a menu, and the script keeps the mark right (AL-R212).
     Only in an app, which is shown in fixed mode: documents and decks stay as they are. */
  const fixed = () => view.inited && view.mode === 'fixed';
  const readMenu = () => { view.menu = !!dQs(D, '[data-vam-go][aria-current="page"]'); };
  /* The person chooses a screen: with a menu it starts at its top, and the list it was chosen in closes */
  function goTo(el) {
    const was = view.screen;
    if (!showScreen(attr(el, 'data-vam-go'))) return;
    endLaunch();
    screens().filter(isHidden).forEach(leaveRow);
    if (!fixed()) return;
    const popup = view.menu ? closest(el, '[popover]') : null;
    if (popup) { try { hidePopover(popup); } catch (e) { /* it is closed already */ } }
    if (view.screen === was) return;
    if (view.menu) scrollWindow(0, 0);
    sendScroll(view.menu ? 0 : scrollY(), SCROLLED_INTERVAL);
  }

  /* The app marks the first document of an app, and its style plays the launch while the mark is there (AL-R250) */
  const endLaunch = () => rmAttr(root, 'data-vam-launch');

  /* A new screen of an app, the first one too, is marked for its opening (FA-R386). Not a widget, and not what is
     shown in auto mode: documents, decks and cards. */
  let openingTimer = 0;
  const endOpening = () => {
    clearTimer(openingTimer);
    rmAttr(root, 'data-vam-opening');
  };
  function startOpening() {
    if (!fixed() || hasAttr(root, 'data-vam-widget')) return;
    setAttr(root, 'data-vam-opening', '');
    openingTimer = setTimer(endOpening, OPENING_TIME);
  }

  /* Toggle (PP-R13) */
  function syncToggle(button) {
    const target = byId(D, attr(button, 'data-vam-toggle'));
    if (target) setAttr(button, 'aria-expanded', isHidden(target) ? 'false' : 'true');
  }
  function toggle(button) {
    const target = byId(D, attr(button, 'data-vam-toggle'));
    if (!target) return;
    if (isHidden(target)) show(target);
    else hide(target);
    syncToggle(button);
    if (isHidden(target)) leaveRow(target);
  }

  /* Sort (PP-R13): number when every cell is one, else text; same header again reverses. */
  const NUMBER = /^[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d+)?$/i;
  const numberOf = (text) => {
    const s = text.trim().replace(/[\s,$€£%]/g, '');
    return NUMBER.test(s) ? Number(s) : NaN;
  };
  function sortTable(table, th) {
    const index = cellIndex(th);
    const last = sorts.get(table);
    const dir = last && last.index === index && last.dir === 'asc' ? 'desc' : 'asc';
    sorts.set(table, { index, dir });
    list(qsa(table, 'tbody')).forEach((body) => {
      const rows = list(children(body)).filter((r) => localName(r) === 'tr');
      const keyed = rows.map((row) => {
        const cell = children(row)[index];
        return { row, text: cell ? textOf(cell).trim() : '' };
      });
      const numeric = keyed.length > 0 && keyed.every((k) => !Number.isNaN(numberOf(k.text)));
      keyed.sort((a, b) => {
        const c = numeric ? numberOf(a.text) - numberOf(b.text) : a.text.localeCompare(b.text, undefined, { numeric: true, sensitivity: 'base' });
        return dir === 'asc' ? c : -c;
      });
      keyed.forEach((k) => append(body, k.row));
    });
    list(qsa(table, 'th')).forEach((h) => rmAttr(h, 'aria-sort'));
    setAttr(th, 'aria-sort', dir === 'asc' ? 'ascending' : 'descending');
  }

  /* Filter (PP-R13): rows or children of #id whose text lacks the input text get `hidden`. */
  function applyFilter(input) {
    const container = byId(D, attr(input, 'data-vam-filter'));
    if (!container) return;
    const needle = inputValue(input).trim().toLowerCase();
    let rows = list(qsa(container, 'tbody > tr'));
    if (rows.length === 0) rows = list(children(container));
    leaveOut(input, rows.filter((r) => needle !== '' && !textOf(r).toLowerCase().includes(needle)));
  }
  /* A row shows when neither the search of its list nor the choice of a Filter leaves it out (AL-R331) */
  const leftOut = new Map();
  function leaveOut(by, rows) {
    const was = leftOut.get(by) || [];
    leftOut.set(by, rows);
    const out = new Set(Array.from(leftOut.values()).flat());
    was.forEach((r) => { if (!out.has(r)) show(r); });
    rows.forEach(hide);
    list(dQsa(D, '[data-vam-none]')).forEach((line) => {
      const all = list(qsa(before(line), '[data-vam-is]'));
      if (all.length > 0 && all.every(isHidden)) show(line);
      else hide(line);
    });
    leaveRow(null);
  }
  function pick(radio) {
    const scope = byId(D, attr(radio, 'data-vam-pick'));
    if (!scope || !checked(radio)) return;
    const value = attr(radio, 'value');
    leaveOut(scope, list(qsa(scope, '[data-vam-is]')).filter((r) => value !== '' && attr(r, 'data-vam-is') !== value));
  }

  /* Pop-ups (AL-R300 to R305). A box is the pop-up of a Dialog or a Detail; one is open at a time. What an agent drew
     in its own HTML is never one of ours, so it never keeps new data back. */
  let current = null; // the open box: { box, opener }
  let held = null; // the newest `render` that waits for the pop-ups to close
  const drawn = new WeakMap(); // the fields of a box as they were drawn
  const isOpen = (el) => { try { return hasAttr(el, 'open') || matches(el, ':popover-open'); } catch (e) { return hasAttr(el, 'open'); } };
  const isBox = (el) => localName(el) === 'dialog' && !!qs(el, '[data-vam-close]'); // only VAM can write that mark
  const popUps = () => list(dQsa(D, 'dialog,.vam-b-menu,.vam-b-confirm,.vam-b-morelist')).filter((el) => isOpen(el)
    && (localName(el) !== 'dialog' || isBox(el) || (!!asking && el === asking.box)) && !closest(el, '.vam-b-html'));
  const isPanel = (box) => hasAttr(box, 'popover');
  const isOver = (box) => hasAttr(box, 'open');
  const live = (turn) => !!turn && turn === current && isOpen(turn.box);
  /* The open box that holds `el`, or null */
  const turnOf = (el) => (live(current) && contains(current.box, el) ? current : null);
  /* What the person fills in: not the tabs in a box, and not the search of a list there */
  const isField = (c) => !hasAttr(c, 'data-vam-filter') && (attr(c, 'type') !== 'radio' || !!closest(c, 'form'));
  const noteDrawn = (box) => {
    if (!drawn.has(box)) drawn.set(box, list(qsa(box, CONTROLS)).filter(isField).map((c) => [c, readControl(c)]));
  };
  const isChanged = (box) => (drawn.get(box) || []).some(([c, was]) => JSON.stringify(readControl(c)) !== JSON.stringify(was));
  function shut(el) {
    try {
      if (isOver(el)) closeModal(el);
      else hidePopover(el);
    } catch (e) { /* it is closed already */ }
  }
  const shutMenus = () => popUps().forEach((el) => { if (!current || el !== current.box) shut(el); });
  function put(box) {
    if (isPanel(box) && beside.matches && showPopover) showPopover(box);
    else showModal(box);
  }
  function openBox(opener) {
    const box = byId(D, attr(opener, 'data-vam-open'));
    if (!box || !showModal || isOpen(box) || hasAttr(root, 'data-vam-widget')) return;
    popUps().forEach(shut);
    endLaunch();
    noteDrawn(box);
    current = { box, opener };
    put(box);
    const field = isPanel(box) ? null : list(qsa(box, 'input,select,textarea')).find((c) => attr(c, 'type') !== 'hidden');
    focusEl(field || box);
  }
  /* Close the open box, and give the focus back to its button */
  function closeBox() {
    if (!current) return;
    const { box, opener } = current;
    current = null;
    if (asking && contains(box, asking.form)) closeQuestion();
    popUps().forEach((p) => { if (p === box || contains(box, p)) shut(p); });
    focusEl(opener, { preventScroll: true });
  }
  /* A panel whose row nobody sees any more closes (AL-R305). `part` is the screen, the tabs or the section that was
     left. Without it a choice or a search hid the row, and then a panel with typed text stays. */
  function leaveRow(part) {
    if (!live(current) || !isPanel(current.box) || visible(current.opener)) return;
    if (part ? !contains(part, current.opener) : isChanged(current.box)) return;
    closeBox();
    letIn();
  }
  function letIn() {
    if (!held || popUps().length > 0) return;
    const { m, p } = held;
    held = null;
    swap(m, p);
  }
  /* A pop-up closed, also one that the browser closed, or a section */
  function onToggle(e) {
    const el = e.target;
    // The browser closed the question, as with Escape
    if (asking && el === asking.box && !isOpen(el)) goBack(closeQuestion());
    if (current && !isOpen(current.box)) closeBox();
    // An agent's own button can name a box of ours. Only our marks open one, else nothing could close it.
    if (isEl(el) && isBox(el) && isOpen(el) && !(current && el === current.box)) shut(el);
    if (isEl(el) && localName(el) === 'details' && !hasAttr(el, 'open')) leaveRow(el);
    letIn();
  }
  /* The app became wider or narrower than 1,000 px: a panel moves, and keeps its text and the focus */
  function onWidth() {
    if (!live(current) || !isPanel(current.box)) return;
    const el = activeOf(D);
    shut(current.box);
    put(current.box);
    if (isEl(el) && contains(current.box, el)) focusEl(el);
    // The question stays above a box that was just opened again
    if (asking) {
      closeModal(asking.box);
      showModal(asking.box);
      if (isEl(el)) focusEl(el);
    }
  }

  /* Auto height (PP-R14) */
  let lastHeight = -1;
  let lastSent = 0;
  let sizeTimer = 0;
  function measure() {
    const h = Math.ceil(rect(root).height);
    return Math.min(MAX_HEIGHT, Math.max(MIN_HEIGHT, Number.isFinite(h) ? h : MIN_HEIGHT));
  }
  function sendSize() {
    sizeTimer = 0;
    const height = measure();
    if (height === lastHeight) return;
    const wait = lastSent + SIZE_INTERVAL - Date.now();
    if (wait > 0) {
      if (!sizeTimer) sizeTimer = setTimer(sendSize, wait);
      return;
    }
    lastHeight = height;
    lastSent = Date.now();
    send('size', { height });
  }
  function watchSize() {
    if (ResizeObserver) new ResizeObserver(sendSize).observe(root);
    listen(W, 'resize', sendSize, false);
    sendSize();
  }

  /* scroll is at most 10/s: the latest y wins and goes out when the interval has passed */
  let lastScroll = 0;
  let scrollTimer = 0;
  let scrollNext = 0;
  let toldScreen = null; // the screen the app knows
  function flushScroll() {
    scrollTimer = 0;
    lastScroll = Date.now();
    const place = { y: scrollNext };
    // The app needs the screen to build an app again at the same place (AL-R213)
    if (fixed() && (view.screen !== null || toldScreen !== null)) place.screen = toldScreen = view.screen;
    send('scroll', place);
  }
  function sendScroll(y, interval = SCROLL_INTERVAL) {
    scrollNext = y;
    if (scrollTimer) return;
    const wait = lastScroll + interval - Date.now();
    if (wait > 0) scrollTimer = setTimer(flushScroll, wait);
    else flushScroll();
  }
  /* fixed mode: the frame itself scrolls, and the app keeps the place for the next build of the page (AL-R125) */
  function onScroll() {
    const y = scrollY();
    if (y !== scrollNext) sendScroll(y, SCROLLED_INTERVAL);
  }
  const opened = new Map();

  /* Links: `#id` is handled here (no webview follows it in the frame, 1a), `data-vam-href` asks the app */
  function hashLink(link) {
    let id = attr(link, 'href').slice(1);
    try { id = decodeURIComponent(id); } catch (e) { /* keep the raw id */ }
    const target = id === '' ? null : byId(D, id);
    if (id !== '' && !target) return;
    if (view.mode === 'auto') sendScroll(target ? Math.max(0, Math.round(rect(target).top + scrollY())) : 0);
    else if (target) scrollTo(target, { block: 'start' });
    else W.scrollTo(0, 0);
  }

  /* A form sends the action it names. One that asks first names it in `data-vam-asks` (FA-R320). */
  const FORMS = 'form[data-vam-action],form[data-vam-asks]';
  const actionOf = (el) => (hasAttr(el, 'data-vam-asks') ? attr(el, 'data-vam-asks') : attr(el, 'data-vam-action'));
  const sends = (el) => hasAttr(el, 'data-vam-action') || hasAttr(el, 'data-vam-asks');

  /* Actions (design 4.3): disable while pending, on error restore the fields and show the message */
  const CONTROLS = 'input,select,textarea,button';
  const readControl = (c) => {
    const n = localName(c);
    return n === 'input' ? { value: inputValue(c), checked: checked(c) } : n === 'textarea' ? { value: areaValue(c) } : n === 'select' ? { value: selectValue(c) } : {};
  };
  const writeControl = (c, s) => {
    try {
      const n = localName(c);
      if (n === 'input') {
        if ((attr(c, 'type') || '').toLowerCase() === 'file') return; // a script may not set a file input
        setInputValue(c, s.value);
        setChecked(c, s.checked);
      } else if (n === 'textarea') setAreaValue(c, s.value);
      else if (n === 'select') setSelectValue(c, s.value);
    } catch (e) { /* one control failing must not stop the rest */ }
  };
  const messageEl = (el) => {
    const form = closest(el, 'form');
    return (form && qs(form, '[data-vam-message]')) || dQs(D, '[data-vam-message]');
  };
  function formValues(form) {
    const values = Object.create(null);
    new FormData(form).forEach((v, k) => { if (typeof v === 'string') values[k] = v; });
    return values;
  }
  function startAction(el, form) {
    const name = actionOf(el);
    let values = Object.create(null);
    if (form) values = formValues(form);
    else if (hasAttr(el, 'name')) values[attr(el, 'name')] = attr(el, 'value') || '';
    const scope = form || el;
    const msg = messageEl(el);
    if (new TextEncoder().encode(JSON.stringify(values)).length > MAX_VALUES_BYTES) {
      if (msg) setText(msg, 'There is too much data to send.');
      return;
    }
    const targets = form ? list(qsa(form, CONTROLS)) : [el];
    const snapshot = targets.map((c) => [c, readControl(c)]);
    const disabled = targets.filter((c) => !hasAttr(c, 'disabled'));
    const clickId = uuid();
    disabled.forEach((c) => setAttr(c, 'disabled', ''));
    const timer = setTimer(() => expireAction(clickId), ACTION_TIMEOUT);
    // The pressed form's action name finds the message box again after a `render` (PL-R21).
    const pressedForm = form || closest(el, 'form');
    const formAction = pressedForm ? actionOf(pressedForm) : null;
    // The box it was pressed in, or the panel it was pressed beside (AL-R303, R304)
    const turn = turnOf(scope);
    if (form) sent.add(form);
    pending.set(clickId, { scope, snapshot, disabled, msg, timer, formAction, turn, panel: turn ? null : current });
    send('action', { name, values, clickId, state: { screen: view.screen, scrollY: scrollY() } });
  }
  /* No answer yet: re-enable. A late answer still closes its box, for an outside action can wait long for a yes. */
  function expireAction(clickId) {
    const p = pending.get(clickId);
    if (!p) return;
    p.disabled.forEach((c) => rmAttr(c, 'disabled'));
    p.disabled = [];
    p.late = true;
  }
  function finishAction(m) {
    const p = freePress(m.clickId);
    if (!p) return;
    const message = typeof m.message === 'string' ? m.message : '';
    if (!m.ok && !p.late) p.snapshot.forEach((s) => writeControl(s[0], s[1]));
    if (m.ok) forget(p);
    // The box stays with the message, and its fields go back, so it is not sent twice by mistake
    if (m.ok && message && live(p.turn)) (drawn.get(p.turn.box) || []).forEach((s) => { writeControl(s[0], s[1]); typed.delete(s[0]); });
    if (p.msg && (p.turn || !p.late)) setText(p.msg, message);
    if (m.ok && !(message && p.turn) && answers(p)) {
      closeBox();
      letIn();
    }
  }
  /* A good answer closes the box it was pressed in, and the panel beside it when nothing was typed there */
  const answers = (p) => live(p.turn) || (live(p.panel) && isPanel(p.panel.box) && !isOver(p.panel.box) && !isChanged(p.panel.box));

  /* What was typed, chosen or ticked and not sent yet stays over new data (FA-R186). A form counts as sent from its
     press on, until it is changed again; after a press that worked, what it held is forgotten. */
  const typed = new Set();
  const sent = new WeakSet();
  /* Not where it was changed again, as it can be when the answer is late */
  const forget = (p) => p.snapshot.forEach((s) => { if (sent.has(closest(s[0], 'form'))) typed.delete(s[0]); });
  const NOT_FILLED = ['hidden', 'submit', 'button', 'reset', 'image'];
  /* What a control is found again by, or null. `forms` holds the key of each form already read. */
  function partKey(c, forms) {
    const n = localName(c);
    const type = n === 'input' ? inputType(c) : '';
    if ((n !== 'input' && n !== 'textarea' && n !== 'select') || NOT_FILLED.includes(type)) return null;
    // A search has no form. The number in a table's id moves with the data, so its column heads tell the table.
    if (hasAttr(c, 'data-vam-filter')) {
      const id = attr(c, 'data-vam-filter');
      const over = byId(D, id);
      const heads = over ? list(qsa(over, 'thead th')).map(textIn) : [];
      return JSON.stringify([id.replace(/^(vam-tbl)\d+$/, '$1'), attr(c, 'aria-label'), heads]);
    }
    const form = closest(c, FORMS);
    const name = attr(c, 'name');
    if (!form || !name) return null;
    if (!forms.has(form)) {
      // Not the hidden input that a toggle draws beside its checkbox: showing or hiding a toggle keeps the form
      const toggles = list(qsa(form, 'input[type="checkbox"]')).map((b) => attr(b, 'name'));
      const drawnIn = list(qsa(form, 'input[type="hidden"]')).map((h) => [attr(h, 'name'), attr(h, 'value')])
        .filter((h) => !toggles.includes(h[0]));
      forms.set(form, [actionOf(form), drawnIn]);
    }
    return JSON.stringify([forms.get(form), name, type === 'radio' || type === 'checkbox' ? inputValue(c) : null]);
  }
  /* The controls of the page by key, those that are exactly alike in page order. One pass, however many rows. */
  function fields() {
    const byKey = new Map();
    const forms = new Map();
    list(dQsa(D, 'input,select,textarea')).forEach((c) => {
      const key = partKey(c, forms);
      if (key === null) return;
      if (byKey.has(key)) byKey.get(key).push(c);
      else byKey.set(key, [c]);
    });
    return byKey;
  }
  /* A field put back by hand to what the page drew holds nothing typed */
  function asDrawn(c) {
    const n = localName(c);
    if (n === 'textarea') return areaValue(c) === areaDrawn(c);
    if (n === 'select') {
      const options = list(qsa(c, 'option'));
      const first = options.find((o) => optionDrawn(o)) || options[0];
      return !first || selectValue(c) === optionValue(first);
    }
    const type = inputType(c);
    return type === 'radio' || type === 'checkbox' ? checked(c) === checkedDrawn(c) : inputValue(c) === inputDrawn(c);
  }
  function typedNow() {
    const was = [];
    if (typed.size === 0) return was;
    fields().forEach((group, key) => group.forEach((c, at) => {
      if (!typed.has(c) || asDrawn(c) || (!hasAttr(c, 'data-vam-filter') && sent.has(closest(c, 'form')))) return;
      was.push({ key, at, of: group.length, state: readControl(c) });
    }));
    return was;
  }
  function retype(was) {
    typed.clear();
    if (was.length === 0) return;
    const now = fields();
    was.forEach((w) => {
      try {
        const group = now.get(w.key);
        // Among exactly alike ones the place counts only while their number stays
        if (!group || group.length !== w.of) return;
        const c = group[w.at];
        const type = localName(c) === 'input' ? inputType(c) : '';
        const box = closest(c, 'dialog');
        if (box && isBox(box)) noteDrawn(box); // so what comes back still counts as changed there
        if (type === 'radio') { if (w.state.checked) setChecked(c, true); }
        else if (type === 'checkbox') setChecked(c, w.state.checked);
        else if (localName(c) !== 'select' || list(qsa(c, 'option')).some((o) => optionValue(o) === w.state.value)) writeControl(c, w.state);
        else return; // the choice is gone, and what is drawn now is not the person's
        typed.add(c);
        if (hasAttr(c, 'data-vam-filter')) applyFilter(c);
      } catch (e) { /* one control failing must not stop the rest */ }
    });
  }

  /* Render (PL-R9 to PL-R16, PL-R19 to PL-R21): swap the body in place, keep screen, open parts, scroll, focus.
     With `fresh` the body is a new screen: none of that is kept, and it shows at the height asked for (FA-R385). */
  function freePress(clickId) {
    const p = clickId === undefined ? undefined : pending.get(clickId);
    if (!p) return undefined;
    pending.delete(clickId);
    clearTimer(p.timer);
    p.disabled.forEach((c) => rmAttr(c, 'disabled'));
    return p;
  }
  /* The parsed body is inert; script elements and inline handlers are dropped as well (PL-R15). */
  function parseBody(html) {
    const doc = parseHtml(parser, html, 'text/html');
    const body = bodyOf(doc);
    list(qsa(body, 'script')).forEach((el) => removeChild(parentOf(el), el));
    list(qsa(body, '*')).forEach((el) => {
      list(attributes(el)).map(attrName).forEach((n) => { if (n.slice(0, 2).toLowerCase() === 'on') rmAttr(el, n); });
    });
    return list(childNodes(body)).map((n) => adopt(D, n));
  }
  function focusKey() {
    const el = activeOf(D);
    if (!isEl(el) || el === bodyOf(D)) return null;
    // Ids shift with new data, so a button that opens a box is found by its text and place (AL-R302)
    if (hasAttr(el, 'data-vam-open')) {
      const all = openers();
      return { texts: all.map(openerText), at: all.indexOf(el) };
    }
    const id = attr(el, 'id');
    const name = attr(el, 'name');
    const key = id || name ? { id, name } : {};
    // A field of a form, or a search, is found as its text is, with the cursor (FA-R186)
    try {
      const part = partKey(el, new Map());
      if (part !== null) {
        const group = fields().get(part);
        const caret = carets[localName(el)];
        Object.assign(key, { part, at: group.indexOf(el), of: group.length, caret: caret && [caret[0](el), caret[1](el)] });
      }
    } catch (e) { /* by id or name */ }
    return key.id || key.name || key.part ? key : null;
  }
  const openers = () => list(dQsa(D, '[data-vam-open]'));
  const openerText = (el) => attr(el, 'aria-label') || textIn(el);
  function refocus(key) {
    if (!key) return;
    if (key.texts) {
      const all = openers();
      const at = sameText(key.texts, key.at, all.map(openerText));
      if (at >= 0) focusEl(all[at], { preventScroll: true });
      return;
    }
    const group = key.part ? fields().get(key.part) : undefined;
    if (group && group.length === key.of) {
      const found = group[key.at];
      focusEl(found, { preventScroll: true });
      const caret = carets[localName(found)];
      if (caret && key.caret && key.caret[0] !== null) caret[2](found, key.caret[0], key.caret[1]);
      return;
    }
    if (key.part) return; // its form is gone, and the cursor moves to no other row
    let el = key.id ? byId(D, key.id) : null;
    if (!el && key.name) el = list(dQsa(D, '[name]')).find((n) => attr(n, 'name') === key.name) || null;
    if (el) { try { focusEl(el); } catch (e) { /* focus is a courtesy */ } }
  }
  function swapBody(nodes) {
    const body = bodyOf(D);
    const anchor = parentOf(script) === body ? script : null;
    const old = list(childNodes(body)).filter((n) => n !== script);
    const put = (n) => (anchor ? insertBefore(body, n, anchor) : append(body, n));
    old.forEach((n) => removeChild(body, n));
    try {
      nodes.forEach(put);
    } catch (e) {
      nodes.forEach((n) => { if (parentOf(n) === body) removeChild(body, n); });
      old.forEach(put);
      throw e;
    }
  }
  /* What the person opened (CO-R118 to CO-R121): tabs, sections and toggled parts, noted before a swap
     and put back after it. A tab set is a group of radio inputs that share a name outside any form (one
     inside a form is an answer). Ids of tabs shift when the data changes, so labels and places are used. */
  const textIn = (el) => (el ? textOf(el).trim() : '');
  function tabSets() {
    const labels = list(dQsa(D, 'label'));
    const sets = new Map();
    list(dQsa(D, 'input[type="radio"][name]')).forEach((radio) => {
      const name = attr(radio, 'name');
      if (!name || closest(radio, 'form') || hasAttr(radio, 'data-vam-pick')) return;
      const id = attr(radio, 'id');
      const label = (id && labels.find((l) => attr(l, 'for') === id)) || closest(radio, 'label');
      if (!sets.has(name)) sets.set(name, []);
      sets.get(name).push({ radio, label: textIn(label) });
    });
    return Array.from(sets.values());
  }
  /* The place in `now` of item `at` of `was`: the same text, counted among equal texts; -1 when gone. */
  function sameText(was, at, now) {
    const nth = was.slice(0, at).filter((t) => t === was[at]).length;
    const places = now.map((t, i) => (t === was[at] ? i : -1)).filter((i) => i >= 0);
    return was[at] !== '' && places.length > nth ? places[nth] : -1;
  }
  const allDetails = () => list(dQsa(D, 'details')).map((el) => ({ el, text: textIn(qs(el, 'summary')) }));
  const openTabs = () => tabSets().map((set) => ({ labels: set.map((t) => t.label), at: set.findIndex((t) => checked(t.radio)) }));
  const openDetails = () => allDetails().map((d) => ({ text: d.text, open: hasAttr(d.el, 'open') }));
  function hiddenToggles() {
    const hidden = new Map();
    list(dQsa(D, '[data-vam-toggle]')).forEach((b) => {
      const id = attr(b, 'data-vam-toggle');
      const target = byId(D, id);
      if (target) hidden.set(id, isHidden(target));
    });
    return hidden;
  }
  /* The choice of each Filter, by its value only: when that is gone, the new page starts with All (AL-R332) */
  const picks = () => {
    const bars = list(dQsa(D, '[role="radiogroup"]')).map((bar) => ({ field: attr(bar, 'aria-label'), all: list(qsa(bar, '[data-vam-pick]')) }));
    return bars.filter((b) => b.all.length > 0);
  };
  const openPicks = () => picks().map((b) => ({ field: b.field, value: b.all.filter(checked).map((r) => attr(r, 'value'))[0] }));
  function reopenPicks(was) {
    const now = picks();
    was.forEach((b, i) => {
      const at = sameText(was.map((o) => o.field), i, now.map((n) => n.field));
      const radio = at >= 0 && now[at].all.find((r) => attr(r, 'value') === b.value);
      if (radio) setChecked(radio, true);
    });
  }
  /* How to put back what the person has open. Each part stands alone: one that cannot be read starts as drawn. */
  function openParts() {
    const back = [];
    [[openTabs, reopenTabs], [openDetails, reopenDetails], [hiddenToggles, reopenToggles], [openPicks, reopenPicks], [typedNow, retype]].forEach(([read, reopen]) => {
      try {
        const was = read();
        back.push(() => reopen(was));
      } catch (e) { /* keep going */ }
    });
    return back;
  }
  function reopenTabs(was) {
    tabSets().forEach((set, i) => {
      const old = was[i];
      if (!old || old.at < 0) return;
      let at = sameText(old.labels, old.at, set.map((t) => t.label));
      if (at < 0 && set.length === old.labels.length) at = old.at;
      if (at >= 0) setChecked(set[at].radio, true);
    });
  }
  function reopenDetails(was) {
    const now = allDetails();
    const apply = (d, open) => { if (open) setAttr(d.el, 'open', ''); else rmAttr(d.el, 'open'); };
    const from = was.map((d) => d.text);
    const to = now.map((d) => d.text);
    const place = from.map((t, i) => sameText(from, i, to));
    was.forEach((d, i) => {
      if (place[i] >= 0) apply(now[place[i]], d.open);
      else if (was.length === now.length && place.indexOf(i) < 0) apply(now[i], d.open);
    });
  }
  function reopenToggles(was) {
    list(dQsa(D, '[data-vam-toggle]')).forEach((b) => {
      const id = attr(b, 'data-vam-toggle');
      const target = byId(D, id);
      if (!target || !was.has(id)) return;
      if (was.get(id)) hide(target);
      else show(target);
    });
  }
  function render(m) {
    if (typeof m.body !== 'string' || m.body.length > MAX_BODY || new TextEncoder().encode(m.body).length > MAX_BODY) return;
    if (m.clickId !== undefined && (typeof m.clickId !== 'string' || !CLICK_ID.test(m.clickId))) return;
    if (m.message !== undefined && (typeof m.message !== 'string' || m.message.length > MAX_MESSAGE)) return;
    if (m.fresh !== undefined && !isFresh(m.fresh)) return;
    const p = freePress(m.clickId);
    if (p) forget(p); // the press worked
    if (p && answers(p)) closeBox();
    if (m.fresh) { // a new screen waits for no box
      closeQuestion();
      closeBox();
      popUps().forEach(shut);
    }
    held = { m, p };
    letIn();
  }
  const isFresh = (f) => obj(f) && Object.keys(f).length === 1 && Number.isInteger(f.scrollY) && f.scrollY >= 0;
  function swap(m, p) {
    const { fresh } = m;
    const screen = view.screen;
    const y = fresh ? fresh.scrollY : scrollY();
    // Without a place to go back to, the focus stays on the page itself
    const focus = fresh ? null : focusKey();
    const reopen = fresh ? [] : openParts();
    endLaunch();
    endOpening();
    try {
      swapBody(parseBody(m.body));
    } catch (e) {
      return;
    }
    leftOut.clear();
    if (fresh) {
      typed.clear();
      startOpening();
    }
    // Each step after the swap stands alone: one failing must not skip the rest.
    const step = (fn) => { try { fn(); } catch (e) { /* keep going */ } };
    step(readMenu);
    step(() => {
      if (fresh || !(screen !== null && showScreen(screen))) {
        const all = screens();
        view.screen = null;
        if (all.length > 0) showScreen(attr(all[0], 'data-vam-screen'));
      }
    });
    reopen.forEach(step);
    step(setUp);
    step(() => scrollWindow(0, y));
    step(() => { if (fixed() && view.screen !== screen) sendScroll(scrollY(), SCROLLED_INTERVAL); });
    step(() => refocus(focus));
    if (typeof m.message === 'string') {
      step(() => {
        const form = p && p.formAction !== null
          ? list(dQsa(D, FORMS)).find((f) => actionOf(f) === p.formAction)
          : undefined;
        const box = (form && qs(form, '[data-vam-message]')) || dQs(D, '[data-vam-message]');
        if (box) setText(box, m.message);
      });
    }
    if (view.mode === 'auto') step(sendSize);
  }

  /* Print (PP-R40): all screens, details open, print(); then put the page back */
  let printing = false;
  function print() {
    if (printing) return;
    printing = true;
    closeQuestion();
    letIn();
    const hiddenScreens = screens().filter(isHidden);
    const closed = list(dQsa(D, 'details')).filter((d) => !hasAttr(d, 'open'));
    let timer = 0;
    const restore = () => {
      if (!printing) return;
      printing = false;
      clearTimer(timer);
      listenOff();
      removeClass(classList(root), 'vam-print');
      hiddenScreens.forEach(hide);
      closed.forEach((d) => rmAttr(d, 'open'));
    };
    const onAfter = () => restore();
    const listenOff = () => unlisten(W, 'afterprint', onAfter, false);
    addClass(classList(root), 'vam-print');
    hiddenScreens.forEach(show);
    closed.forEach((d) => setAttr(d, 'open', ''));
    listen(W, 'afterprint', onAfter, false);
    try {
      printWindow();
      timer = setTimer(restore, 5000);
    } catch (e) {
      restore();
    }
  }

  /* Messages from the app (only from window.parent) */
  const obj = (v) => !!v && typeof v === 'object';
  function init(m) {
    if (view.inited || (m.mode !== 'auto' && m.mode !== 'fixed') || typeof m.readOnly !== 'boolean') return;
    view.inited = true;
    view.mode = m.mode;
    view.readOnly = m.readOnly;
    const r = m.restore;
    if (obj(r)) {
      if (typeof r.screen === 'string') toldScreen = r.screen;
      // The screen is gone from this version: the app stays at the top of the first one, and says so (AL-R213)
      if (typeof r.screen === 'string' && !showScreen(r.screen) && fixed()) sendScroll(0, SCROLLED_INTERVAL);
      else if (typeof r.scrollY === 'number' && r.scrollY >= 0) W.scrollTo(0, r.scrollY);
    } else startOpening(); // a page built again has `restore`, and plays no opening
    if (view.mode === 'auto') watchSize();
    else listen(W, 'scroll', onScroll, false);
  }
  function slide(m) {
    // Whether to send `slide` is the app's call by page kind; the runtime just applies it.
    if (!Number.isInteger(m.n) || m.n < 1) return;
    const slides = screens();
    if (m.n <= slides.length) showScreen(attr(slides[m.n - 1], 'data-vam-screen'));
  }
  /* Light or dark, contrast and spacing (AL-R611): the document holds every set of colours, so three marks on <html>
     are all it takes. A word it does not know: nothing changes. */
  const LOOK = { mode: ['light', 'dark'], contrast: ['normal', 'high'], spacing: ['normal', 'compact'] };
  function look(m) {
    const names = Object.keys(LOOK);
    if (names.every((name) => LOOK[name].includes(m[name]))) names.forEach((name) => setAttr(root, 'data-vam-' + name, m[name]));
  }
  function onMessage(e) {
    const m = e.data;
    if (e.source !== PARENT || !obj(m) || m.vam !== 'bridge' || m.v !== 1) return;
    if (m.type === 'init') init(m);
    else if (m.type === 'look') look(m);
    else if (m.type === 'print') print();
    else if (m.type === 'slide') slide(m);
    else if (m.type === 'render') render(m);
    else if (m.type === 'result' && typeof m.clickId === 'string' && typeof m.ok === 'boolean'
      && (m.message === undefined || (typeof m.message === 'string' && m.message.length <= MAX_MESSAGE))) finishAction(m);
  }

  /* A button that opens a new chat with its text in the box (TD-R53). The app checks the words. */
  let asked = -ASK_INTERVAL;
  function ask(el) {
    const now = W.performance.now();
    if (now - asked < ASK_INTERVAL) return;
    asked = now;
    const text = attr(el, 'data-vam-ask');
    send('ask', hasAttr(el, 'data-vam-ask-name') ? { text, name: attr(el, 'data-vam-ask-name') } : { text });
  }

  /* A press beside a box over the app closes it, unless something was typed. One that began inside is a selection. */
  let downInside = false;
  const outside = (e, box) => {
    const b = rect(box);
    return e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom;
  };
  const besideBox = (e) => live(current) && e.target === current.box && isOver(current.box) && outside(e, current.box);
  const besideQuestion = (e) => !!asking && e.target === asking.box && outside(e, asking.box);
  function onDown(e) { downInside = !besideBox(e) && !besideQuestion(e); }
  /* A row with a Detail opens where it is pressed, but not on something that has its own use */
  function pressRow(t) {
    const row = closest(t, 'button,a,input,select,textarea,label,summary,dialog,[popover]') ? null : closest(t, 'tr,.vam-b-item');
    const opener = row && qs(row, '[data-vam-open]');
    if (opener && String(selection()) === '') openBox(opener);
  }

  /* Events from the page */
  function onClick(e) {
    const t = e.target;
    if (!isEl(t)) return;
    if (asking && contains(asking.box, t)) {
      preventDefault(e);
      const button = closest(t, 'button');
      if (button) answer(button);
      else if (!downInside && besideQuestion(e)) goBack(closeQuestion()); // a press beside it says no
      return;
    }
    const press = asker(t);
    if (press) {
      preventDefault(e);
      if (!hasAttr(press.button, 'disabled') && isFilledIn(press.form)) question(press.form, press.drawnIn, press.button);
      return;
    }
    if (besideBox(e)) {
      if (!downInside && !isChanged(current.box)) { closeBox(); letIn(); }
      return;
    }
    const el = closest(t, '[data-vam-open],[data-vam-close],[data-vam-go],[data-vam-toggle],button[data-vam-action],[data-vam-href],[data-vam-ask],a[href],th');
    if (!el) { pressRow(t); return; }
    if (hasAttr(el, 'data-vam-open')) { preventDefault(e); openBox(el); }
    else if (hasAttr(el, 'data-vam-close')) { preventDefault(e); closeBox(); letIn(); }
    else if (hasAttr(el, 'data-vam-go')) { preventDefault(e); goTo(el); }
    else if (hasAttr(el, 'data-vam-toggle')) { preventDefault(e); toggle(el); }
    else if (hasAttr(el, 'data-vam-action')) { preventDefault(e); if (!hasAttr(el, 'disabled')) startAction(el, null); }
    else if (hasAttr(el, 'data-vam-href')) {
      preventDefault(e);
      const url = attr(el, 'data-vam-href');
      if (url && url.length <= MAX_URL) {
        const now = Date.now();
        const last = opened.get(url);
        if (last === undefined || now - last >= OPEN_DEDUPE) {
          opened.set(url, now);
          send('open', { url });
        }
      }
      shutMenus();
    } else if (hasAttr(el, 'data-vam-ask')) {
      preventDefault(e);
      if (e.isTrusted === true && !hasAttr(el, 'disabled')) {
        ask(el);
        shutMenus();
        if (turnOf(el)) { closeBox(); letIn(); }
      }
    } else if (localName(el) === 'a') {
      preventDefault(e);
      if (attr(el, 'href').charAt(0) === '#') hashLink(el);
    } else if (!closest(el, 'tbody')) {
      const table = closest(el, '[data-vam-sort]');
      if (table) sortTable(table, el);
    }
  }
  /* The question of a form that asks (FA-R320, FA-R334) is drawn here: a modal box of its own in the body, outside
     the page's `<main>`, so that no style of the page selects it or is inherited by it. What the page drew in the
     form holds its words and buttons, and is never shown. The answer is tied to the form by this object alone. */
  let asking = null; // { box, form, from, menu }
  function question(form, drawnIn, from) {
    if (!showModal || asking || !contains(bodyOf(D), form)) return;
    const box = newElement(D, 'dialog');
    setAttr(box, 'class', 'vam-b-confirm');
    setAttr(box, 'role', 'alertdialog');
    setAttr(box, 'aria-label', attr(drawnIn, 'aria-label') || '');
    setAttr(box, 'tabindex', '-1');
    list(childNodes(drawnIn)).forEach((n) => append(box, copyOf(n, true)));
    list(qsa(box, 'button')).forEach((b) => {
      rmAttr(b, 'popovertarget');
      rmAttr(b, 'popovertargetaction');
      setAttr(b, 'type', 'button');
    });
    // A menu closes under a box that is over the app
    const menu = closest(form, '.vam-b-menu');
    asking = { box, form, from: isEl(from) ? from : null, menu };
    const body = bodyOf(D);
    if (parentOf(script) === body) insertBefore(body, box, script);
    else append(body, box);
    showModal(box);
    focusEl(qs(box, '.vam-b-cancel') || box);
  }
  function closeQuestion() {
    const was = asking;
    if (!was) return null;
    asking = null;
    try { closeModal(was.box); } catch (e) { /* it is closed already */ }
    const parent = parentOf(was.box);
    if (parent) removeChild(parent, was.box);
    return was;
  }
  /* The focus goes back to where the question was asked from; in a menu that closed, to the menu's button */
  function goBack(was) {
    if (!was) return;
    let to = was.from;
    if (was.menu && !isOpen(was.menu)) {
      const id = attr(was.menu, 'id');
      to = list(dQsa(D, '[popovertarget]')).find((b) => attr(b, 'popovertarget') === id) || to;
    }
    if (to && contains(bodyOf(D), to)) focusEl(to, { preventScroll: true });
    letIn();
  }
  function answer(button) {
    if (hasAttr(button, 'disabled')) return;
    const yes = !matches(button, '.vam-b-cancel');
    const was = closeQuestion();
    if (yes && contains(bodyOf(D), was.form)) {
      // Before new data is let in, which draws the form anew
      startAction(was.form, was.form);
      shutMenus();
    }
    goBack(was);
  }
  /* No submit follows the answer, so what a field must hold is checked before the question, as the browser does before
     a submit. It says there what is missing. */
  const isFilledIn = (form) => hasAttr(form, 'novalidate') || reportValidity(form);
  /* The button of the page that opens a question, and the words that question has in the same form */
  function asker(t) {
    const button = closest(t, 'button[popovertarget]');
    if (!button || attr(button, 'popovertargetaction') === 'hide') return null;
    const drawnIn = byId(D, attr(button, 'popovertarget'));
    const form = drawnIn && matches(drawnIn, '.vam-b-confirm') ? closest(drawnIn, 'form') : null;
    return form ? { button, form, drawnIn } : null;
  }
  /* A form that asks never sends by a submit: Enter in a field and each submit button open the question instead */
  function askFirst(form, sub) {
    const first = qs(form, '.vam-b-confirm');
    // It says that it asks and has no question: nothing is sent
    if (!first) return hasAttr(form, 'data-vam-asks');
    const near = isEl(sub) ? closest(sub, '.vam-b-confirm') : null;
    question(form, near && contains(form, near) ? near : first, activeOf(D));
    return true;
  }
  function onSubmit(e) {
    const form = e.target;
    // PP-R76: a blocked form-action would otherwise blank the frame in WebView2. A dialog form
    // does not navigate and must keep closing its dialog.
    const sub = e.submitter;
    const method = ((isEl(sub) && hasAttr(sub, 'formmethod') ? attr(sub, 'formmethod') : isEl(form) ? attr(form, 'method') : '') || '').toLowerCase();
    if (method !== 'dialog') preventDefault(e);
    if (isEl(form) && localName(form) === 'form' && sends(form)) {
      if (askFirst(form, sub)) return;
      startAction(form, form);
      shutMenus();
    }
  }
  function onInput(e) {
    const t = e.target;
    if (!isEl(t)) return;
    typed.add(t);
    const form = closest(t, 'form');
    if (form) sent.delete(form);
    if (hasAttr(t, 'data-vam-filter')) applyFilter(t);
    else if (hasAttr(t, 'data-vam-pick')) pick(t);
    else if (attr(t, 'type') === 'radio') leaveRow(parentOf(t)); // a tab
  }
  function onKey(e) {
    const t = e.target;
    // The browser closes a box over the app by itself, and a question or a menu first
    if (e.key === 'Escape' && !e.isComposing && live(current) && popUps().length === 1 && !isOver(current.box)) {
      closeBox();
      letIn();
      return;
    }
    if ((e.key === 'Enter' || e.key === ' ') && isEl(t) && localName(t) === 'th' && closest(t, '[data-vam-sort]') && !closest(t, 'tbody')) {
      preventDefault(e);
      sortTable(closest(t, '[data-vam-sort]'), t);
    }
  }

  /* ready carries the sha256 of this file's own text (PP-R54); without crypto.subtle the app writes it
     into <meta name="vam-runtime"> and it is echoed. */
  async function ownHash() {
    if (subtle && script) {
      const bytes = new TextEncoder().encode(textOf(script));
      const digest = new Uint8Array(await subtle.digest('SHA-256', bytes));
      return list(digest).map((b) => b.toString(16).padStart(2, '0')).join('');
    }
    const meta = dQs(D, 'meta[name="vam-runtime"]');
    return meta ? attr(meta, 'content') || '' : '';
  }

  /* Boot set-up of the body's nodes, run again after a `render` (PL-R11) */
  function setUp() {
    list(dQsa(D, '[data-vam-pick]')).forEach(pick);
    list(dQsa(D, '[data-vam-toggle]')).forEach(syncToggle);
    list(dQsa(D, '[data-vam-sort] th')).forEach((th) => { if (!closest(th, 'tbody')) setAttr(th, 'tabindex', '0'); });
  }

  listen(W, 'message', onMessage, false);
  listen(D, 'click', onClick, true);
  listen(D, 'submit', onSubmit, true);
  listen(D, 'input', onInput, true);
  listen(D, 'keydown', onKey, true);
  listen(D, 'pointerdown', onDown, true);
  listen(D, 'toggle', onToggle, true);
  listen(D, 'close', onToggle, true);
  if (beside.addEventListener) listen(beside, 'change', onWidth, false);
  const all = screens();
  readMenu();
  if (all.length > 0) showScreen(attr(all[0], 'data-vam-screen'));
  setUp();
  if (hasAttr(root, 'data-vam-launch')) setTimer(endLaunch, LAUNCH_TIME);
  ownHash().then((runtime) => { if (typeof runtime === 'string' && HASH.test(runtime)) send('ready', { runtime }); }, () => {});
})();
