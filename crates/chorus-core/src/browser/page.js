// Runs in an isolated world of the page: it shares the DOM with the site's own
// scripts but not their globals, so a page cannot replace what is used here.
// The body of an async function; `c` is the command, the return value goes to
// `browser.rs`. State lives as long as the document does.
const S = (globalThis.__chorus ??= { next: 1, byRef: new Map(), refOf: new WeakMap(), filled: new Set() });
const clip = (s, n) => { s = String(s ?? '').replace(/\s+/g, ' ').trim(); return s.length > n ? s.slice(0, n) + '…' : s; };
const sleep = ms => new Promise(r => setTimeout(r, ms));
const own = (proto, key) => Object.getOwnPropertyDescriptor(proto, key);

const refFor = el => {
  let n = S.refOf.get(el);
  if (!n) { n = S.next++; S.refOf.set(el, n); S.byRef.set(n, new WeakRef(el)); }
  return n;
};
const here = extra => ({ url: location.href, origin: location.origin, title: document.title, ...extra });
const fail = error => here({ error });

const ROLES = { A: 'link', BUTTON: 'button', SELECT: 'select', TEXTAREA: 'textbox', SUMMARY: 'button', CANVAS: 'canvas', VIDEO: 'video', AUDIO: 'audio' };
const roleOf = el => {
  const r = el.getAttribute('role');
  if (r) return r.split(' ')[0];
  if (el.tagName === 'INPUT') {
    const t = el.type;
    return { checkbox: 'checkbox', radio: 'radio', submit: 'button', button: 'button', reset: 'button', image: 'button',
             range: 'slider', file: 'file input', password: 'password field', text: 'textbox' }[t] ?? `${t} textbox`;
  }
  if (el.isContentEditable) return 'textbox';
  return ROLES[el.tagName] ?? 'clickable';
};
const nameOf = el => {
  const by = el.getAttribute('aria-labelledby');
  if (by) {
    const t = by.split(/\s+/).map(i => el.getRootNode().getElementById?.(i)?.textContent ?? '').join(' ').trim();
    if (t) return clip(t, 120);
  }
  const direct = el.getAttribute('aria-label') || [...(el.labels ?? [])].map(l => l.textContent).join(' ').trim()
    || el.getAttribute('alt') || (['submit', 'button', 'reset'].includes(el.type) && el.tagName === 'INPUT' ? el.value : '');
  if (direct) return clip(direct, 120);
  const field = ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) || el.isContentEditable;
  const text = field ? '' : el.innerText || el.textContent;
  return clip(text || el.getAttribute('placeholder') || el.getAttribute('title')
    || el.querySelector?.('img[alt],svg title')?.getAttribute?.('alt') || el.querySelector?.('svg title')?.textContent
    || el.getAttribute('name') || el.id || '', 120);
};
const LIVE = 'a[href],button,input:not([type=hidden]),select,textarea,summary,canvas,video,audio,[contenteditable=""],[contenteditable=true],[onclick],'
  + ['button', 'link', 'checkbox', 'radio', 'tab', 'menuitem', 'menuitemcheckbox', 'menuitemradio', 'option', 'switch', 'combobox', 'textbox', 'searchbox', 'slider', 'spinbutton', 'treeitem']
    .map(r => `[role=${r}]`).join(',') + ',[tabindex]:not([tabindex="-1"]),[draggable=true]';
const isLive = (el, style) => el.matches(LIVE)
  // A plain div made clickable by a framework: the outermost one that shows a hand.
  || (style.cursor === 'pointer' && el.parentElement && getComputedStyle(el.parentElement).cursor !== 'pointer' && !el.closest('a,button,label'));
const shown = el => el.checkVisibility ? el.checkVisibility({ checkVisibilityCSS: true }) : el.getClientRects().length > 0;

const describe = el => {
  let s = `[${refFor(el)}] ${roleOf(el)}`;
  const n = nameOf(el);
  if (n) s += ` ${JSON.stringify(n)}`;
  if (el.tagName === 'INPUT' && el.type === 'password') s += el.value ? ' (filled)' : ' (empty; use fill_secret)';
  else if (el.type === 'checkbox' || el.type === 'radio') s += el.checked ? ' (checked)' : ' (not checked)';
  else if (el.tagName === 'SELECT') {
    s += ` = ${JSON.stringify([...el.selectedOptions].map(o => clip(o.label, 60)).join(', '))}`;
    const all = [...el.options].map(o => clip(o.label, 40));
    s += ` options: ${all.slice(0, 20).join(' | ')}${all.length > 20 ? ` … ${all.length} in all` : ''}`;
  } else if (el.tagName === 'INPUT' && el.type === 'file') s += el.files.length ? ` = ${[...el.files].map(f => f.name).join(', ')}` : ' (no file)';
  else if (['INPUT', 'TEXTAREA'].includes(el.tagName) && !['submit', 'button', 'reset', 'image'].includes(el.type)) s += ` = ${JSON.stringify(clip(el.value, 160))}`;
  if (el.tagName === 'A') { const h = el.getAttribute('href'); if (h && !h.startsWith('javascript:')) s += ` → ${clip(h, 100)}`; }
  for (const a of ['expanded', 'selected', 'pressed', 'current', 'checked', 'invalid']) {
    const v = el.getAttribute('aria-' + a);
    if (v && v !== 'false') s += ` (${a}${v === 'true' ? '' : ' ' + v})`;
    else if (v === 'false' && a === 'expanded') s += ' (collapsed)';
  }
  if (el.disabled || el.getAttribute('aria-disabled') === 'true') s += ' (disabled)';
  if (el.required) s += ' (required)';
  if (el.getRootNode().activeElement === el) s += ' (focused)';
  return s;
};

const outline = root => {
  const lines = [];
  let buf = '';
  const flush = () => { const t = buf.replace(/\s+/g, ' ').trim(); if (t && t !== '-' && t !== '|') lines.push(t.length > 1200 ? t.slice(0, 1200) + '…' : t); buf = ''; };
  const walk = node => {
    if (node.nodeType === 3) { buf += node.data; return; }
    if (node.nodeType === 9 || node.nodeType === 11) { for (const k of node.childNodes) walk(k); return; }
    if (node.nodeType !== 1 || ['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'HEAD', 'LINK', 'META'].includes(node.tagName)) return;
    const style = getComputedStyle(node);
    if (style.display === 'none') return;
    if (style.display !== 'contents' && !shown(node)) return;
    const live = isLive(node, style);
    if (live) {
      flush();
      lines.push(describe(node));
      // Its text is its name already; only things inside that act on their own are listed.
      if (['A', 'BUTTON', 'INPUT', 'SELECT', 'TEXTAREA', 'CANVAS', 'VIDEO', 'AUDIO', 'SUMMARY'].includes(node.tagName) || !node.querySelector(LIVE)) return;
    }
    if (node.tagName === 'IFRAME') {
      flush();
      let doc = null;
      try { doc = node.contentDocument; } catch {}
      if (doc?.body) { lines.push(`(frame ${clip(node.title || node.src, 100)})`); walk(doc.body); flush(); lines.push('(end of frame)'); }
      else lines.push(`(frame ${clip(node.title || node.src, 120)}: from another site, cannot be read here)`);
      return;
    }
    if (node.tagName === 'IMG') { if (node.alt) buf += ` (image: ${clip(node.alt, 100)}) `; else if (!node.complete || !node.naturalWidth) buf += ` (broken image: ${clip(node.src, 100)}) `; return; }
    if (node.tagName === 'BR') { flush(); return; }
    const block = !style.display.startsWith('inline') && style.display !== 'contents' && !['TD', 'TH'].includes(node.tagName);
    if (block) flush();
    if (/^H[1-6]$/.test(node.tagName)) buf = '#'.repeat(+node.tagName[1]) + ' ';
    else if (node.tagName === 'LI') buf = '- ';
    if (node.tagName === 'SLOT') { for (const k of node.assignedNodes().length ? node.assignedNodes() : node.childNodes) walk(k); }
    else for (const k of (node.shadowRoot ?? node).childNodes) walk(k);
    if (['TD', 'TH'].includes(node.tagName)) buf += ' | ';
    if (block) flush();
  };
  walk(root);
  flush();
  return lines;
};

/** Until the page stops changing, at most `most` ms. */
const quiet = async most => {
  const start = Date.now();
  let last = start;
  const o = new MutationObserver(() => { last = Date.now(); });
  o.observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
  while (Date.now() - start < most && Date.now() - last < 200) await sleep(50);
  o.disconnect();
};

const target = () => {
  if (c.selector) {
    const el = document.querySelector(c.selector);
    if (!el) throw `nothing matches ${c.selector}`;
    return el;
  }
  const el = S.byRef.get(c.ref)?.deref();
  if (!el || !el.isConnected) throw `[${c.ref}] is not on the page any more; look again for new numbers`;
  return el;
};
/** Center of `el` in the top page's viewport, through same-origin frames. */
const center = el => {
  const r = el.getBoundingClientRect();
  let x = r.left + r.width / 2, y = r.top + r.height / 2, w = el.ownerDocument.defaultView;
  while (w && w !== window && w.frameElement) { const f = w.frameElement.getBoundingClientRect(); x += f.left; y += f.top; w = w.parent; }
  return { x, y, w: r.width, h: r.height };
};
const ready = el => {
  el.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
  if (el.disabled) throw `[${refFor(el)}] is disabled`;
  if (!shown(el)) throw `[${refFor(el)}] is hidden`;
  const r = el.getBoundingClientRect();
  if (!c.force && r.width && r.height) {
    let top = el.ownerDocument.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    while (top?.shadowRoot) { const inner = top.shadowRoot.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2); if (!inner || inner === top) break; top = inner; }
    const label = top?.closest?.('label');
    if (top && top !== el && !el.contains(top) && !top.contains(el) && label?.control !== el && !(el.getRootNode() instanceof ShadowRoot))
      throw `[${refFor(el)}] is covered by ${describe(top)}. Deal with that first, or pass force: true`;
  }
  try { el.animate([{ outline: '3px solid #6C5CE7', outlineOffset: '2px' }, { outline: '3px solid transparent', outlineOffset: '2px' }], 700); } catch {}
};
const mouse = (el, type, extra = {}) => {
  const r = el.getBoundingClientRect();
  const o = { bubbles: true, cancelable: true, composed: true, view: el.ownerDocument.defaultView, detail: 1,
              clientX: r.left + r.width / 2, clientY: r.top + r.height / 2, ...extra };
  return el.dispatchEvent(type.startsWith('pointer') ? new PointerEvent(type, { pointerId: 1, isPrimary: true, pointerType: 'mouse', ...o }) : new MouseEvent(type, o));
};
const setValue = (el, value) => {
  const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  el.focus({ preventScroll: true });
  own(proto, 'value').set.call(el, value);
  el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, data: value, inputType: 'insertText' }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
};
const editable = el => el && (el.isContentEditable || el.tagName === 'TEXTAREA'
  || (el.tagName === 'INPUT' && !['checkbox', 'radio', 'submit', 'button', 'reset', 'image', 'file', 'range', 'color'].includes(el.type)));

const press = (el, combo) => {
  const parts = combo === '+' ? ['+'] : combo.split('+');
  const raw = parts.pop() || '+';
  const mods = parts.map(p => p.toLowerCase());
  const has = (...n) => n.some(x => mods.includes(x));
  const names = { enter: 'Enter', return: 'Enter', tab: 'Tab', esc: 'Escape', escape: 'Escape', space: ' ', backspace: 'Backspace', delete: 'Delete',
                  up: 'ArrowUp', down: 'ArrowDown', left: 'ArrowLeft', right: 'ArrowRight', pageup: 'PageUp', pagedown: 'PageDown', home: 'Home', end: 'End' };
  const key = names[raw.toLowerCase()] ?? (raw.length > 1 ? raw : has('shift') ? raw.toUpperCase() : raw);
  const doc = el.ownerDocument;
  const code = key === ' ' ? 'Space' : /^[a-z]$/i.test(key) ? 'Key' + key.toUpperCase() : /^\d$/.test(key) ? 'Digit' + key : key;
  const codes = { Enter: 13, Tab: 9, Escape: 27, ' ': 32, Backspace: 8, Delete: 46, ArrowUp: 38, ArrowDown: 40, ArrowLeft: 37, ArrowRight: 39, PageUp: 33, PageDown: 34, Home: 36, End: 35 };
  const o = { key, code, bubbles: true, cancelable: true, composed: true, metaKey: has('cmd', 'meta'), ctrlKey: has('ctrl', 'control'), altKey: has('alt', 'option'), shiftKey: has('shift') };
  const fire = type => {
    const e = new KeyboardEvent(type, o);
    const n = codes[key] ?? key.toUpperCase().charCodeAt(0);
    for (const k of ['keyCode', 'which']) Object.defineProperty(e, k, { get: () => n });
    return el.dispatchEvent(e);
  };
  if (fire('keydown')) {
    const win = doc.scrollingElement;
    const plain = !o.metaKey && !o.ctrlKey && !o.altKey;
    if (o.metaKey || o.ctrlKey) {
      if (key.toLowerCase() === 'a') el.select ? el.select() : doc.execCommand('selectAll');
      else if (key.toLowerCase() === 'z') doc.execCommand(o.shiftKey ? 'redo' : 'undo');
    } else if (key === 'Enter') {
      if (el.tagName === 'TEXTAREA' || el.isContentEditable) doc.execCommand(el.isContentEditable ? 'insertParagraph' : 'insertText', false, '\n');
      else if (el.matches('a[href],button,summary,input[type=submit],input[type=button]')) el.click();
      else if (el.form) {
        const b = [...el.form.elements].find(x => x.type === 'submit' && !x.disabled);
        if (b) b.click(); else HTMLFormElement.prototype.requestSubmit.call(el.form);
      }
    } else if (key === ' ' && el.matches('button,summary,input[type=checkbox],input[type=radio],input[type=submit]')) el.click();
    else if (key === 'Tab') {
      const all = [...doc.querySelectorAll('a[href],button,input,select,textarea,summary,[tabindex],[contenteditable=true]')].filter(x => x.tabIndex >= 0 && !x.disabled && shown(x));
      const i = all.indexOf(el);
      (all[(i + (o.shiftKey ? -1 : 1) + all.length) % all.length] ?? el).focus();
    } else if (key === 'Escape') {
      const d = [...doc.querySelectorAll('dialog[open]')].pop();
      if (d && d.dispatchEvent(new Event('cancel', { cancelable: true }))) d.close();
      doc.querySelectorAll('[popover]:popover-open').forEach(p => p.hidePopover());
    } else if (key === 'Backspace' || key === 'Delete') doc.execCommand(key === 'Backspace' ? 'delete' : 'forwardDelete');
    else if (['ArrowUp', 'ArrowDown'].includes(key) && el.tagName === 'INPUT' && ['number', 'range', 'date', 'time'].includes(el.type)) {
      key === 'ArrowUp' ? el.stepUp() : el.stepDown();
      el.dispatchEvent(new Event('input', { bubbles: true })); el.dispatchEvent(new Event('change', { bubbles: true }));
    } else if (['PageUp', 'PageDown', 'Home', 'End'].includes(key) && !editable(el)) {
      const h = doc.defaultView.innerHeight * 0.9;
      ({ PageUp: () => win.scrollBy(0, -h), PageDown: () => win.scrollBy(0, h), Home: () => win.scrollTo(0, 0), End: () => win.scrollTo(0, win.scrollHeight) })[key]();
    } else if (key.length === 1 && plain && editable(el)) doc.execCommand('insertText', false, key);
  }
  (doc.activeElement ?? el).dispatchEvent(new KeyboardEvent('keyup', o));
};

if (c.origin && c.origin !== location.origin) return fail('the page moved to another site; look again first');

try {
  switch (c.do) {
    case 'look': {
      if (c.settle) await quiet(c.settle);
      const root = c.ref || c.selector ? target() : document.body;
      if (!root) return here({ lines: [] });
      const e = document.scrollingElement ?? document.documentElement;
      return here({ lines: outline(root), view: [innerWidth, innerHeight, Math.round(scrollY), Math.round(e.scrollHeight)] });
    }
    case 'text': return here({ text: (c.ref || c.selector ? target() : document.querySelector('main,article,[role=main]') ?? document.body).innerText });
    case 'where': { const el = target(); el.scrollIntoView({ block: 'center', behavior: 'instant' }); await sleep(60); return here({ at: center(el), name: describe(el) }); }
    case 'click': {
      const el = target();
      ready(el);
      const name = describe(el);
      const b = c.button === 'right' ? 2 : c.button === 'middle' ? 1 : 0;
      const m = { button: b, buttons: b === 2 ? 2 : b === 1 ? 4 : 1, metaKey: !!c.cmd, shiftKey: !!c.shift };
      for (const t of ['pointerover', 'mouseover', 'pointermove', 'mousemove']) mouse(el, t);
      for (let i = 1; i <= (c.count ?? 1); i++) {
        mouse(el, 'pointerdown', m);
        if (mouse(el, 'mousedown', { ...m, detail: i })) (el.closest('a[href],button,input,select,textarea,[tabindex],[contenteditable=true]') ?? el).focus?.({ preventScroll: true });
        mouse(el, 'pointerup', { ...m, buttons: 0 });
        mouse(el, 'mouseup', { ...m, buttons: 0, detail: i });
        if (b === 2) mouse(el, 'contextmenu', m);
        else if (b === 0 && el.click && !c.cmd && !c.shift && i === 1) el.click();
        else mouse(el, b ? 'auxclick' : 'click', { ...m, detail: i });
      }
      if (c.count === 2) mouse(el, 'dblclick', { ...m, detail: 2 });
      return here({ name });
    }
    case 'type': {
      const el = target();
      ready(el);
      if (el.tagName === 'INPUT' && el.type === 'password' && !c.password_ok) return here({ password: true });
      if (el.isContentEditable) {
        el.focus();
        const s = el.ownerDocument.getSelection();
        s.selectAllChildren(el);
        if (c.append) s.collapseToEnd();
        el.ownerDocument.execCommand('insertText', false, c.text);
      } else if (editable(el) || ['range', 'color'].includes(el.type)) {
        if (el.readOnly) throw `[${refFor(el)}] is read-only`;
        setValue(el, c.append ? el.value + c.text : c.text);
        if (!c.append && c.text && !el.value) throw `[${refFor(el)}] did not accept that value (type ${el.type})`;
      } else throw `[${refFor(el)}] is not a text field`;
      if (c.submit) press(el, 'Enter');
      return here({ name: describe(el) });
    }
    case 'press': {
      const el = c.ref || c.selector ? target() : document.activeElement ?? document.body;
      if (c.ref || c.selector) el.focus();
      for (let i = 0; i < Math.min(c.count ?? 1, 50); i++) press(document.activeElement && !(c.ref || c.selector) ? document.activeElement : el, c.key);
      return here({});
    }
    case 'select': {
      const el = target();
      ready(el);
      if (el.tagName !== 'SELECT') throw `[${refFor(el)}] is not a select; click it and pick from the list that opens`;
      const want = [].concat(c.value).map(String);
      const hit = want.map(w => [...el.options].find(o => o.value === w || o.label.trim() === w.trim()));
      const miss = want.filter((_, i) => !hit[i]);
      if (miss.length) throw `no option ${JSON.stringify(miss[0])}. Options: ${[...el.options].map(o => o.label.trim()).join(' | ')}`;
      for (const o of el.options) o.selected = hit.includes(o);
      el.dispatchEvent(new Event('input', { bubbles: true })); el.dispatchEvent(new Event('change', { bubbles: true }));
      return here({ name: describe(el) });
    }
    case 'scroll': {
      if (!c.direction) { target().scrollIntoView({ block: 'center', behavior: 'instant' }); return here({}); }
      let box = document.scrollingElement ?? document.documentElement;
      if (c.ref || c.selector) for (let p = target(); p; p = p.parentElement) if (p.scrollHeight > p.clientHeight + 4 && /auto|scroll/.test(getComputedStyle(p).overflowY)) { box = p; break; }
      const by = (c.amount ?? 0.8) * ({ left: 1, right: 1 }[c.direction] ? innerWidth : innerHeight);
      box.scrollBy({ behavior: 'instant', top: { up: -by, down: by }[c.direction] ?? 0, left: { left: -by, right: by }[c.direction] ?? 0 });
      await sleep(120);
      return here({});
    }
    case 'hover': { const el = target(); ready(el); for (const t of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove', 'mousemove']) mouse(el, t); return here({ name: describe(el), at: center(el) }); }
    case 'drag': {
      const from = target();
      const to = S.byRef.get(c.to)?.deref();
      if (!to?.isConnected) throw `[${c.to}] is not on the page any more; look again`;
      from.scrollIntoView({ block: 'nearest', behavior: 'instant' });
      if (from.draggable || from.closest('[draggable=true]')) {
        const src = from.closest('[draggable=true]') ?? from, data = new DataTransfer();
        const fire = (el, t) => { const p = el.getBoundingClientRect(); return el.dispatchEvent(new DragEvent(t, { bubbles: true, cancelable: true, composed: true, dataTransfer: data, clientX: p.left + p.width / 2, clientY: p.top + p.height / 2 })); };
        fire(src, 'dragstart'); await sleep(30); fire(to, 'dragenter'); fire(to, 'dragover'); await sleep(30); fire(to, 'drop'); fire(src, 'dragend');
        return here({ done: true });
      }
      return here({ from: center(from), to: center(to) });
    }
    case 'secret_field': {
      // Asked for before the person is: which field, and where its form goes.
      const el = target();
      if (el.tagName !== 'INPUT' || el.type !== 'password') throw `[${refFor(el)}] is not a password field; a secret may only go into one`;
      if (el.ownerDocument.defaultView.origin !== window.origin && el.ownerDocument.defaultView.location.origin !== location.origin) throw 'that field belongs to another site';
      const form = el.form;
      let to = location.origin;
      if (form) try { to = new URL(own(HTMLFormElement.prototype, 'action').get.call(form), location.href).origin; } catch {}
      return here({ to, name: nameOf(el) });
    }
    case 'secret_fill': {
      const el = target();
      if (el.tagName !== 'INPUT' || el.type !== 'password') throw 'the field changed; look again';
      el.style.setProperty('-webkit-text-security', 'disc', 'important');
      setValue(el, c.value);
      S.filled.add(el);
      return here({ ok: true });
    }
    case 'secret_held': return here({ held: [...S.filled].some(e => e.isConnected && e.value) });
    case 'upload': {
      const el = target();
      if (el.tagName !== 'INPUT' || el.type !== 'file') throw `[${refFor(el)}] is not a file input`;
      const d = new DataTransfer();
      for (const f of c.files) d.items.add(new File([Uint8Array.from(atob(f.data), x => x.charCodeAt(0))], f.name, { type: f.type }));
      el.files = d.files;
      el.dispatchEvent(new Event('input', { bubbles: true })); el.dispatchEvent(new Event('change', { bubbles: true }));
      return here({ name: describe(el) });
    }
    case 'wait': {
      const end = Date.now() + c.ms;
      const seen = () => c.text !== undefined ? document.body?.innerText.includes(c.text)
        : c.gone !== undefined ? !document.body?.innerText.includes(c.gone)
        : c.url !== undefined ? location.href.includes(c.url)
        : c.selector !== undefined ? !!document.querySelector(c.selector) : false;
      const timed = [c.text, c.gone, c.url, c.selector].every(x => x === undefined);
      while (Date.now() < end) { if (seen()) return here({ seen: true }); await sleep(100); }
      return here({ seen: timed || seen() });
    }
    case 'inspect': {
      const el = target();
      const s = getComputedStyle(el), r = el.getBoundingClientRect();
      const keys = ['display', 'position', 'color', 'background-color', 'font-family', 'font-size', 'font-weight', 'line-height', 'letter-spacing', 'text-align', 'margin', 'padding', 'border', 'border-radius', 'box-shadow', 'opacity', 'z-index', 'overflow', 'gap', 'flex-direction', 'justify-content', 'align-items', 'grid-template-columns', 'cursor', 'transition', 'transform'];
      const attrs = [...el.attributes].filter(a => a.name !== 'value' && a.name !== 'style').map(a => `${a.name}=${JSON.stringify(clip(a.value, 200))}`);
      return here({ text: [describe(el), `<${el.tagName.toLowerCase()} ${attrs.join(' ')}>`, `box ${Math.round(r.width)}×${Math.round(r.height)} at ${Math.round(r.left)},${Math.round(r.top)}`,
        ...keys.map(k => [k, s.getPropertyValue(k)]).filter(([, v]) => v && !['none', 'normal', 'auto', '0px', 'all', 'visible'].includes(v)).map(([k, v]) => `${k}: ${clip(v, 160)}`)].join('\n') });
    }
    case 'resources': {
      return here({ list: performance.getEntriesByType('resource').slice(-300).map(e => [e.initiatorType, e.name, e.responseStatus ?? 0, Math.round(e.duration), e.transferSize]) });
    }
  }
  return fail(`unknown command ${c.do}`);
} catch (e) {
  return fail(typeof e === 'string' ? e : `${e?.name ?? 'Error'}: ${e?.message ?? e}`);
}
