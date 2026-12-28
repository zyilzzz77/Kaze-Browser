// What an outside agent may ask of a page. One function, given a number above
// every ref given out so far; it answers with the tools. It runs in a world of
// its own, so the page sees neither it nor its refs. The document is still the
// page's: everything read from it is only data, and nothing here is sent
// anywhere but back to the browser.
first => {
  'use strict';
  const MAX_NODES = 40000;
  const MAX_REFS = 5000;
  const BUDGET_MS = 1500;

  // A form or document gives its fields as properties, so `form.id` can be an
  // <input name="id">. The prototypes' own getters are not fooled.
  const getter = (proto, key) => {
    const get = Object.getOwnPropertyDescriptor(proto, key).get;
    return node => get.call(node);
  };
  const method = (proto, key) => {
    const own = proto[key];
    return (node, ...args) => own.apply(node, args);
  };
  const tagOf = getter(Element.prototype, 'localName');
  const shadowOf = getter(Element.prototype, 'shadowRoot');
  const slotOf = getter(Element.prototype, 'assignedSlot');
  const kidsOf = getter(Node.prototype, 'childNodes');
  const parentNodeOf = getter(Node.prototype, 'parentNode');
  const textOf = getter(Node.prototype, 'textContent');
  const documentOf = getter(Node.prototype, 'ownerDocument');
  const connected = getter(Node.prototype, 'isConnected');
  const baseOf = getter(Node.prototype, 'baseURI');
  const attr = method(Element.prototype, 'getAttribute');
  const has = method(Element.prototype, 'hasAttribute');
  const matches = method(Element.prototype, 'matches');
  const closest = method(Element.prototype, 'closest');
  const rectOf = method(Element.prototype, 'getBoundingClientRect');
  const rectsOf = method(Element.prototype, 'getClientRects');
  const wideOf = getter(Element.prototype, 'clientWidth');
  const tallOf = getter(Element.prototype, 'clientHeight');
  const edgeOf = getter(Element.prototype, 'clientLeft');
  const lidOf = getter(Element.prototype, 'clientTop');
  const rootOf = method(Node.prototype, 'getRootNode');
  const send = method(EventTarget.prototype, 'dispatchEvent');
  // A document does the same, and there `<form name="body">` is enough.
  const bodyOf = getter(Document.prototype, 'body');
  const viewIn = getter(Document.prototype, 'defaultView');
  const scrollerOf = getter(Document.prototype, 'scrollingElement');
  const readyOf = getter(Document.prototype, 'readyState');
  const hiddenOf = getter(Document.prototype, 'hidden');
  const activeOf = getter(Document.prototype, 'activeElement');
  const titleIn = getter(Document.prototype, 'title');
  const command = method(Document.prototype, 'execCommand');
  const matchesIn = (root, selector) => (root.nodeType === 9 ? Document : root.nodeType === 11 ? DocumentFragment : Element)
    .prototype.querySelectorAll.call(root, selector);
  const hitIn = (root, x, y) => (root.nodeType === 9 ? Document : ShadowRoot).prototype.elementFromPoint.call(root, x, y);

  const isElement = node => node.nodeType === 1;
  const viewOf = el => viewIn(documentOf(el)) || globalThis;
  const styleOf = el => viewOf(el).getComputedStyle(el);
  // Not shown as dots.
  const plain = style => ['', 'none', undefined].includes(style.webkitTextSecurity);
  const clean = text => String(text ?? '').replace(/[\s\u0000-\u001f\u007f\u200b-\u200f\u2028-\u202e\u2066-\u2069\ufeff]+/g, ' ').trim();
  const short = (text, most) => {
    const all = Array.from(clean(text).slice(0, most * 2));
    return all.length > most ? `${all.slice(0, most - 1).join('')}…` : all.join('');
  };
  // Page text always stands in quotes, on one line: it cannot pass for a line
  // of the browser's own.
  const quote = (text, most) => JSON.stringify(short(text, most));

  const failure = (fail, more) => Object.assign(new Error(fail), { fail, more });
  const refused = say => failure('script', { say });
  const answer = work => {
    const failed = error => {
      if (error && error.fail) return { fail: error.fail, ...error.more };
      throw error;
    };
    try {
      const value = work();
      return value instanceof Promise ? value.catch(failed) : value;
    } catch (error) {
      return failed(error);
    }
  };

  // ---- The tree as it is shown: open shadow roots, slots and frames ----

  const FRAMES = new Set(['iframe', 'frame']);
  const inside = el => {
    try {
      return FRAMES.has(tagOf(el)) ? el.contentDocument : null;
    } catch {
      return null;
    }
  };
  const children = el => {
    const shadow = shadowOf(el);
    if (shadow) return kidsOf(shadow);
    if (tagOf(el) === 'slot') {
      const given = el.assignedNodes();
      if (given.length) return given;
    }
    return kidsOf(el);
  };
  const parentOf = node => {
    const up = (isElement(node) && slotOf(node)) || parentNodeOf(node);
    if (!up) return null;
    if (up.nodeType === 11) return up.host || null;
    if (up.nodeType === 9) {
      try {
        const view = viewIn(up);
        return view && view.frameElement;
      } catch {
        return null;
      }
    }
    return up;
  };
  const alive = el => {
    for (let depth = 0; depth < 16; depth++) {
      if (!connected(el)) return false;
      const view = viewIn(documentOf(el));
      if (!view) return false;
      if (view === view.top || documentOf(el) === document) return true;
      el = view.frameElement;
      if (!el) return false;
    }
    return false;
  };
  const siteOf = frame => {
    try {
      return new URL(frame.src).host || 'another site';
    } catch {
      return 'another site';
    }
  };

  // ---- Refs ----

  const refs = new Map();
  const numbers = new WeakMap();
  let next = first;
  // Below it every number was given out, here or on another page.
  let known = first;
  const number = el => {
    let own = numbers.get(el);
    if (own === undefined || !refs.has(own)) {
      if (refs.size >= MAX_REFS) return null;
      own ??= next++;
      numbers.set(el, own);
      refs.set(own, el);
    }
    return own;
  };
  const forgetGone = () => {
    for (const [own, el] of refs) if (!alive(el)) refs.delete(own);
  };

  // ---- Looking for a target ----

  // `[value^="a"]` asked letter by letter would spell out a password that the
  // page keeps in the attribute, as React does. CSS takes a CR LF after an
  // escape for one space.
  const asksValue = selector => selector.includes('[') && /(?<![\w-])value(?![\w-])/i.test(
    selector.replace(/\\(?:([\da-f]{1,6})(?:\r\n|\s)?|([^]))/gi, (_, code, sign) => (code
      ? String.fromCodePoint(Math.min(parseInt(code, 16), 0x10ffff)) : sign)));
  const everywhere = selector => {
    const found = [];
    const roots = [document];
    const guarded = asksValue(selector);
    for (let at = 0, seen = 0; at < roots.length && at < 200; at++) {
      let own;
      try {
        own = matchesIn(roots[at], selector);
      } catch {
        throw failure('bad-selector');
      }
      for (const el of own) if (found.push(el) >= 1000 && !guarded) return found;
      for (const el of matchesIn(roots[at], '*')) {
        if ((seen += 1) > MAX_NODES) return found;
        if (guarded && has(el, 'value') && FIELDS.has(tagOf(el)) && secret(el, attr(el, 'value'))) {
          throw refused('A field here holds something secret, so no selector may ask for values. Use a ref from a snapshot.');
        }
        const shadow = shadowOf(el);
        if (shadow) roots.push(shadow);
        const inner = inside(el);
        if (inner) roots.push(inner);
      }
    }
    return found;
  };
  const rendered = el => rectsOf(el).length > 0 && styleOf(el).visibility === 'visible';
  const find = target => {
    if (target.ref !== undefined) {
      const el = refs.get(target.ref);
      if (el && alive(el)) return el;
      throw failure(target.ref >= known ? 'not-found' : 'stale');
    }
    const found = everywhere(target.selector);
    if (!found.length) throw failure('not-found');
    return found.find(rendered) || found[0];
  };
  const disabled = el => {
    if (matches(el, ':disabled')) return true;
    for (let at = el; at; at = parentOf(at)) if (attr(at, 'aria-disabled') === 'true') return true;
    return false;
  };

  // ---- What an element is, and what it is called ----

  const FIELD_ROLES = { search: 'searchbox', number: 'spinbutton', range: 'slider', checkbox: 'checkbox',
    radio: 'radio', button: 'button', submit: 'button', reset: 'button', image: 'button', file: 'file',
    color: 'color', date: 'date', time: 'time', 'datetime-local': 'datetime', month: 'month', week: 'week' };
  const INTERACTIVE = new Set(['button', 'link', 'textbox', 'searchbox', 'combobox', 'listbox', 'option',
    'checkbox', 'radio', 'switch', 'slider', 'spinbutton', 'tab', 'menuitem', 'menuitemcheckbox',
    'menuitemradio', 'treeitem', 'gridcell', 'file', 'color', 'date', 'time', 'datetime', 'month', 'week']);
  const LANDMARKS = new Set(['main', 'navigation', 'banner', 'contentinfo', 'complementary', 'search', 'form',
    'region', 'dialog', 'alertdialog', 'menu', 'menubar', 'toolbar', 'tablist', 'tree', 'radiogroup', 'group',
    'grid']);
  const NAMED_LANDMARKS = new Set(['form', 'region', 'group', 'grid']);
  const SPOKEN = new Set(['alert', 'status']);
  const UNSEEN = new Set(['script', 'style', 'noscript', 'template', 'head', 'meta', 'link', 'title', 'datalist',
    'param', 'source', 'track']);
  const TAG_ROLES = { button: 'button', textarea: 'textbox', summary: 'button', nav: 'navigation', main: 'main',
    aside: 'complementary', form: 'form', dialog: 'dialog', section: 'region', fieldset: 'group', img: 'image',
    svg: 'image', option: 'option', search: 'search' };
  const typeOf = el => (attr(el, 'type') || 'text').toLowerCase();
  const editing = el => el.isContentEditable === true;
  const role = el => {
    const said = (attr(el, 'role') || '').trim().toLowerCase().split(/\s+/)[0];
    if (said && said !== 'presentation' && said !== 'none') return said === 'img' ? 'image' : said;
    const tag = tagOf(el);
    if (tag === 'input') return typeOf(el) === 'hidden' ? '' : FIELD_ROLES[typeOf(el)] || 'textbox';
    if (tag === 'a' || tag === 'area') return has(el, 'href') ? 'link' : '';
    if (tag === 'select') return el.multiple || el.size > 1 ? 'listbox' : 'combobox';
    if (/^h[1-6]$/.test(tag)) return 'heading';
    if (tag === 'header' || tag === 'footer') {
      if (closest(el, 'article,section,main,aside,nav')) return '';
      return tag === 'header' ? 'banner' : 'contentinfo';
    }
    if (Object.hasOwn(TAG_ROLES, tag)) return TAG_ROLES[tag];
    const up = parentOf(el);
    return editing(el) && !(up && editing(up)) ? 'textbox' : '';
  };

  // Shown text below an element, its pictures' names included and never what
  // is written in a field, a line for each line of it.
  const lined = (el, most) => {
    const parts = [];
    let length = 0;
    let nodes = 0;
    const walk = (node, depth) => {
      if (length > most || (nodes += 1) > 400 || depth > 40) return;
      if (node.nodeType === 3) {
        parts.push(node.data.replace(/\s+/g, ' '));
        length += node.data.length;
        return;
      }
      if (!isElement(node)) return;
      const tag = tagOf(node);
      if (UNSEEN.has(tag) || tag === 'textarea' || tag === 'select' || tag === 'input') return;
      if (attr(node, 'aria-hidden') === 'true') return;
      const style = styleOf(node);
      if (style.display === 'none' || style.visibility === 'hidden' || !plain(style)) return;
      const own = attr(node, 'aria-label') || (tag === 'img' ? attr(node, 'alt') : '');
      if (own && node !== el) {
        parts.push(` ${own} `);
        length += own.length;
        return;
      }
      const apart = tag === 'br' || !style.display.startsWith('inline');
      if (apart) parts.push('\n');
      for (const kid of children(node)) walk(kid, depth + 1);
      if (tag === 'svg' && !length) parts.push(textOf(node.querySelector('title') || node).slice(0, most));
      if (apart) parts.push('\n');
    };
    walk(el, 0);
    return parts.join('').split('\n').map(clean).filter(Boolean);
  };
  const said = (el, most) => lined(el, most).join(' ');
  const labelsOf = el => {
    try {
      return Array.from(el.labels || []);
    } catch {
      return [];
    }
  };
  const FIELDS = new Set(['input', 'select', 'textarea']);
  const name = (el, kind) => {
    const by = attr(el, 'aria-labelledby');
    if (by) {
      const root = rootOf(el);
      const texts = by.split(/\s+/).slice(0, 8).map(id => root.getElementById && root.getElementById(id));
      const text = texts.filter(Boolean).map(found => attr(found, 'aria-label') || said(found, 120)).join(' ');
      if (clean(text)) return text;
    }
    const own = attr(el, 'aria-label');
    if (clean(own)) return own;
    const tag = tagOf(el);
    if (tag === 'input') {
      const type = typeOf(el);
      if (type === 'submit' || type === 'reset' || type === 'button') {
        return attr(el, 'value') || attr(el, 'title') || (type === 'button' ? '' : type);
      }
      if (type === 'image') return attr(el, 'alt') || attr(el, 'title') || 'submit';
    }
    if (FIELDS.has(tag)) {
      const text = labelsOf(el).map(label => said(label, 120)).join(' ');
      return [text, attr(el, 'title'), attr(el, 'placeholder'), attr(el, 'name'), attr(el, 'id')].find(clean) || '';
    }
    if (kind === 'textbox') {
      return attr(el, 'title') || attr(el, 'placeholder') || attr(el, 'aria-placeholder') || attr(el, 'data-placeholder') || '';
    }
    if (tag === 'img') return attr(el, 'alt') || attr(el, 'title') || '';
    if (tag === 'fieldset') {
      const legend = el.querySelector('legend');
      return legend ? said(legend, 120) : '';
    }
    if (LANDMARKS.has(kind)) return attr(el, 'title') || '';
    return said(el, 160) || attr(el, 'title') || '';
  };

  // ---- Fields whose content never leaves the page ----

  const SECRET = /pass(?:word|wd|code|phrase)|pwd|\botp\b|one.?time|\b2fa\b|\bmfa\b|(?:verif|security|auth|sms).{0,14}(?:code|kode)|kode.{0,3}(?:verif|otp|keamanan)|kata.?sandi|\bsandi\b|\bpin\b|\bcv[vc]2?\b|\bcsc\b|card.?(?:num|no\b)|cc.?(?:num|no\b|csc|exp)|\biban\b|\bssn\b|secret|token|api.?key|private.?key|seed.?phrase|recovery/i;
  const cardLike = text => {
    const digits = text.replace(/[\s-]/g, '');
    if (!/^\d{13,19}$/.test(digits)) return false;
    let sum = 0;
    for (let at = 0; at < digits.length; at++) {
      let digit = Number(digits[digits.length - 1 - at]);
      if (at % 2 && (digit *= 2) > 9) digit -= 9;
      sum += digit;
    }
    return sum % 10 === 0;
  };
  // Once a field was a password it stays one, though "show password" makes it
  // plain text.
  const secrets = new WeakSet();
  const secret = (el, value) => {
    if (secrets.has(el)) return true;
    const filled = (attr(el, 'autocomplete') || '').toLowerCase().split(/\s+/);
    const words = [attr(el, 'name'), attr(el, 'id'), attr(el, 'placeholder'), attr(el, 'aria-label'), attr(el, 'title')]
      .filter(Boolean).map(word => word.replace(/([a-z])([A-Z])/g, '$1 $2').replace(/_/g, ' '));
    const own = (tagOf(el) === 'input' && typeOf(el) === 'password')
      || filled.some(word => word === 'one-time-code' || word.endsWith('password') || word.startsWith('cc-'))
      || words.some(word => SECRET.test(word)) || labelsOf(el).some(label => SECRET.test(said(label, 120)))
      || !plain(styleOf(el));
    if (own) secrets.add(el);
    return own || cardLike(value);
  };
  const TICKS = new Set(['checkbox', 'radio', 'switch', 'menuitemcheckbox', 'menuitemradio']);
  const valueOf = (el, kind) => {
    const tag = tagOf(el);
    if (tag === 'select') {
      const chosen = Array.from(el.selectedOptions, option => option.label);
      const all = Array.from(el.options).slice(0, 12).map(option => quote(option.label, 40));
      if (el.options.length > 12) all.push(`and ${el.options.length - 12} more`);
      return ` value ${secret(el, '') ? '(filled)' : quote(chosen.join(', '), 80)} options ${all.join(' | ')}`;
    }
    if (tag === 'input') {
      const type = typeOf(el);
      if (type === 'file') return el.files && el.files.length ? ' (filled)' : ' (empty)';
      if (TICKS.has(kind) || INTERACTIVE.has(kind) && kind === 'button') return '';
    } else if (tag !== 'textarea' && !editing(el)) {
      return '';
    }
    const value = FIELDS.has(tag) ? el.value : textOf(el);
    if (!clean(value) && !(tag === 'input' && value)) return ' (empty)';
    return secret(el, value) ? ' (filled)' : ` value ${quote(value, 100)}`;
  };
  const states = (el, kind) => {
    const list = [];
    const flag = (key, yes) => attr(el, `aria-${key}`) === 'true' && list.push(yes);
    if (disabled(el)) list.push('disabled');
    if (TICKS.has(kind)) {
      const on = tagOf(el) === 'input' ? el.checked : attr(el, 'aria-checked') === 'true';
      list.push(on ? 'checked' : 'not checked');
    }
    const open = tagOf(el) === 'summary' ? String(!!el.parentElement && el.parentElement.open) : attr(el, 'aria-expanded');
    if (open === 'true') list.push('expanded');
    if (open === 'false') list.push('collapsed');
    flag('selected', 'selected');
    flag('pressed', 'pressed');
    flag('invalid', 'invalid');
    if (has(el, 'aria-current') && attr(el, 'aria-current') !== 'false') list.push('current');
    if (FIELDS.has(tagOf(el))) {
      if (el.required) list.push('required');
      if (el.readOnly) list.push('read-only');
    }
    return list.length ? ` (${list.join(', ')})` : '';
  };
  // An address as an agent can open it, without what only follows people
  // around, and with what may open an account to others left unsaid.
  const TRACKING = /^(?:utm_\w+|gclid|gbraid|wbraid|dclid|fbclid|msclkid|yclid|igshid|mc_[ce]id)$/i;
  const YOUTUBE = /(?:^|\.)(?:youtube\.com|youtu\.be)$/;
  const KEYS = new Set(['key', 'code', 'sig', 'auth', 'sid', 'sess', 'pass', 'pwd', 'pin', 'otp', 'ticket', 'authorization', 'cvv', 'cvc', 'csc']);
  const KEYLIKE = /token|secret|passw|signature|session|sessid|credential|api_?key|authkey|jwt|csrf|xsrf|sesskey|nonce|saml/;
  const decoded = text => {
    try {
      return decodeURIComponent(text.replace(/\+/g, ' '));
    } catch {
      return text;
    }
  };
  const opens = name => {
    const word = decoded(name).trim().replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase();
    return KEYLIKE.test(word.replace(/[\s-]/g, '_')) || word.split(/[^a-z0-9]+/).some(part => KEYS.has(part));
  };
  // One address can hold another, written out once or twice more.
  const carries = value => {
    for (let depth = 0, text = value; depth < 3; depth++) {
      if (/eyJ[\w-]{8,}\.[\w-]+/.test(text)) return true;
      for (const [, name] of text.matchAll(/(?:^|[?&#;])([^=&?#;]+)=/g)) if (opens(name)) return true;
      const further = decoded(text);
      if (further === text) break;
      text = further;
    }
    return false;
  };
  const unsaid = part => {
    const at = part.indexOf('=');
    if (at < 0) return carries(part) ? '<hidden>' : part;
    const [name, value] = [part.slice(0, at), part.slice(at + 1)];
    return value && (opens(name) || carries(value)) ? `${name}=<hidden>` : part;
  };
  const address = url => {
    const follows = part => {
      const name = decoded(part.split('=')[0]);
      return TRACKING.test(name) || (name === 'pp' && YOUTUBE.test(url.hostname));
    };
    const asked = url.search.slice(1).split('&').filter(part => part && !follows(part)).map(unsaid).join('&');
    const spot = url.hash.split(/([&?;])/).map(part => (part.startsWith('#') ? `#${unsaid(part.slice(1))}` : unsaid(part))).join('');
    return `${url.origin === location.origin ? '' : url.origin}${url.pathname.replace(/eyJ[\w-]{8,}\.[\w.-]+/g, '<hidden>')}${asked && `?${asked}`}${spot === '#' ? '' : spot}`;
  };
  const leadsTo = el => {
    try {
      const url = new URL(el.href);
      return ` -> ${/^https?:$/.test(url.protocol) ? short(address(url), 200) : url.protocol}`;
    } catch {
      return '';
    }
  };

  // The page's document and every shadow root and readable frame in it.
  const roots = () => {
    const all = [document];
    for (let at = 0, seen = 0; at < all.length && at < 200 && seen < MAX_NODES; at++) {
      for (const el of matchesIn(all[at], '*')) {
        if ((seen += 1) > MAX_NODES) break;
        const deeper = shadowOf(el) || inside(el);
        if (deeper) all.push(deeper);
      }
    }
    return all;
  };

  // ---- Sound and video ----

  const clock = seconds => {
    if (seconds === Infinity) return 'live';
    if (!(seconds >= 0)) return '?';
    const [hours, minutes, rest] = [seconds / 3600, (seconds / 60) % 60, seconds % 60].map(Math.floor);
    const two = part => String(part).padStart(2, '0');
    return hours ? `${hours}:${two(minutes)}:${two(rest)}` : `${minutes}:${two(rest)}`;
  };
  // Asked of the element itself: what a player writes beside it stands still
  // while its controls are hidden.
  const players = () => {
    const found = [];
    for (const root of roots()) found.push(...matchesIn(root, 'video,audio'));
    return found;
  };
  const runs = el => !el.paused && !el.ended;
  const there = el => (el.currentSrc || el.srcObject) && rendered(el) && rectOf(el).width > 2 && rectOf(el).height > 2;
  const onMedia = el => {
    const now = el.ended ? 'ended' : el.paused ? 'paused' : el.seeking || el.readyState < 3 ? 'buffering' : 'playing';
    const called = clean(attr(el, 'aria-label') || attr(el, 'title'));
    return `${tagOf(el)}${called ? ` ${quote(called, 80)}` : ''} ${now} ${clock(el.currentTime)} / ${clock(el.duration)}`
      + `${el.muted ? ' muted' : ''} volume ${Math.round(el.volume * 100)}%`;
  };
  const media = () => {
    const found = players();
    return found.filter(runs).concat(found.filter(el => !runs(el) && there(el))).slice(0, 3).map(onMedia);
  };
  // The one a person would mean: what is heard, then what plays, then what
  // was stopped last here, then the largest.
  let player = null;
  const control = ({ action, volume }) => {
    const area = el => (rendered(el) ? rectOf(el).width * rectOf(el).height : 0);
    const last = player && alive(player.el) ? player.el : null;
    const rank = el => (runs(el) ? (el.muted || !el.volume ? 2 : 3) : el === last ? 1 : 0);
    const el = players().filter(one => one.currentSrc || one.srcObject || runs(one) || one === last)
      .sort((one, other) => rank(other) - rank(one) || area(other) - area(one))[0];
    if (!el) throw refused('There is no sound or video on this page yet.');
    const own = { el, action, volume, refused: null };
    player = own;
    if (action === 'play') {
      // Not waited for: it may take as long as the file does to load.
      Promise.resolve(el.play()).catch(error => {
        if (error.name === 'NotAllowedError') own.refused = 'autoplay';
        else if (error.name !== 'AbortError') own.refused = 'failed';
      });
    } else if (action === 'pause') el.pause();
    else if (action === 'mute') el.muted = true;
    else if (action === 'unmute') el.muted = false;
    else if (action === 'volume') el.volume = volume / 100;
    return {};
  };
  const played = () => {
    if (!player || !alive(player.el)) throw failure('stale');
    const { el, action, volume, refused: no } = player;
    const took = { play: () => runs(el), pause: () => el.paused, mute: () => el.muted, unmute: () => !el.muted,
      volume: () => Math.abs(el.volume * 100 - volume) < 1 };
    return { media: onMedia(el), took: took[action] ? took[action]() : true, refused: no };
  };

  // ---- Where things are ----

  // Where a frame's own page begins within the page around it.
  const cornerOf = frame => {
    const rect = rectOf(frame);
    const style = styleOf(frame);
    return { x: rect.left + frame.clientLeft + (parseFloat(style.paddingLeft) || 0),
      y: rect.top + frame.clientTop + (parseFloat(style.paddingTop) || 0) };
  };
  // The top corner of the frame an element is in, in the page's own viewport.
  const offset = el => {
    let x = 0;
    let y = 0;
    for (let depth = 0, at = el; depth < 16; depth++) {
      const view = viewIn(documentOf(at));
      if (!view || documentOf(at) === document) break;
      at = view.frameElement;
      if (!at) break;
      const corner = cornerOf(at);
      x += corner.x;
      y += corner.y;
    }
    return { x, y };
  };
  const seat = el => {
    const { left, top, right, bottom } = rectOf(el);
    const { x, y } = offset(el);
    return { left: left + x, top: top + y, right: right + x, bottom: bottom + y };
  };
  const common = (one, other) => ({ left: Math.max(one.left, other.left), top: Math.max(one.top, other.top),
    right: Math.min(one.right, other.right), bottom: Math.min(one.bottom, other.bottom) });
  const outside = (rect, box) => {
    const { left, top, right, bottom } = common(rect, box);
    return right - left < Math.min(1, rect.right - rect.left) || bottom - top < Math.min(1, rect.bottom - rect.top);
  };

  const given = value => !!value && value !== 'none';
  // Holds even what is fixed or absolute below it. Words within a line are
  // never moved or kept apart, whatever their style asks for.
  const holds = style => given(style.filter) || given(style.backdropFilter)
    || (!['inline', 'contents'].includes(style.display)
      && (given(style.transform) || given(style.translate) || given(style.scale) || given(style.rotate)
        || given(style.perspective) || /layout|paint|strict|content/.test(style.contain || '')
        || /transform|translate|scale|rotate|perspective|filter/.test(style.willChange || '')));
  const onTop = el => {
    try {
      return matches(el, ':modal,:popover-open');
    } catch {
      return false;
    }
  };
  // What shows of the elements, for one look at a page standing still. A list
  // cuts off what lies past its edge, and so does each frame and the view.
  const sight = () => {
    const through = new Map();
    const wholes = new Map();
    const cut = (up, box, by) => ({ ...common(up, box), box, by, up });
    const whole = doc => {
      let own = wholes.get(doc);
      if (own) return own;
      const view = viewIn(doc);
      const frame = doc === document || !view ? null : view.frameElement;
      if (frame) {
        const { x, y } = offset(bodyOf(doc) || doc.documentElement);
        own = cut(around(frame), { left: x, top: y, right: x + view.innerWidth, bottom: y + view.innerHeight }, null);
      } else {
        const box = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
        own = { ...box, box, by: null, up: null };
      }
      wholes.set(doc, own);
      return own;
    };
    const below = el => {
      let own = through.get(el);
      if (own) return own;
      own = around(el);
      const style = styleOf(el);
      const tag = tagOf(el);
      // The page's own overflow is the view's.
      const page = tag === 'html' || (tag === 'body' && (style.overflowX || 'visible') !== 'visible'
        && (up => !up || (styleOf(up).overflowX || 'visible') === 'visible')(parentOf(el)));
      const apart = !['inline', 'contents'].includes(style.display) && el.offsetWidth !== undefined;
      if (apart && !page) {
        const paint = /paint|strict|content/.test(style.contain || '') || style.contentVisibility === 'auto';
        const [across, down] = [style.overflowX, style.overflowY].map(flow => paint || (flow || 'visible') !== 'visible');
        if (across || down) {
          const rect = rectOf(el);
          const { x, y } = offset(el);
          const wide = el.offsetWidth > 0 ? rect.width / el.offsetWidth : 1;
          const tall = el.offsetHeight > 0 ? rect.height / el.offsetHeight : 1;
          const left = rect.left + x + edgeOf(el) * wide;
          const top = rect.top + y + lidOf(el) * tall;
          own = cut(own, { left: across ? left : -Infinity, right: across ? left + wideOf(el) * wide : Infinity,
            top: down ? top : -Infinity, bottom: down ? top + tallOf(el) * tall : Infinity }, el);
        }
      }
      through.set(el, own);
      return own;
    };
    // Through what an element itself is seen.
    const around = el => {
      const doc = documentOf(el);
      const { position } = styleOf(el);
      let at = onTop(el) ? null : parentOf(el);
      const same = () => at && documentOf(at) === doc;
      if (position === 'fixed' || position === 'absolute') {
        while (same()) {
          const style = styleOf(at);
          if (holds(style) || (position === 'absolute' && (style.position || 'static') !== 'static')) break;
          at = parentOf(at);
        }
      }
      return same() ? below(at) : whole(doc);
    };
    // The nearest edge that leaves nothing of the element to see, if any.
    const hides = (el, rect = seat(el)) => {
      let left = rect;
      for (let at = around(el); at; at = at.up) {
        if (outside(rect, at.box) || outside(left, at.box)) return at;
        left = common(left, at.box);
      }
      return null;
    };
    return { around, below, hides };
  };
  const placed = (el, look) => {
    const rect = seat(el);
    if (rect.bottom <= 0) return 'above';
    if (rect.top >= innerHeight) return 'below';
    const edge = look.hides(el, rect);
    if (!edge) return '';
    if (edge.by) return 'off its list';
    if (rect.bottom <= edge.box.top) return 'above';
    return rect.top >= edge.box.bottom ? 'below' : 'aside';
  };

  // ---- Snapshot ----

  // Everything there is to tell of the page, in its order. `core` is what a
  // thing is, whatever part of the page is on screen.
  const gather = interactiveOnly => {
    const started = performance.now();
    const look = sight();
    const place = el => placed(el, look);
    const entries = [];
    let nodes = 0;
    let cut = false;
    let flow = null;
    const spent = () => {
      if (cut) return true;
      nodes += 1;
      if (nodes > MAX_NODES || (nodes % 128 === 0 && performance.now() - started > BUDGET_MS)) cut = true;
      return cut;
    };
    const add = entry => {
      flow = null;
      entry.core ??= entry.line;
      entries.push(entry);
      return entry;
    };
    const enter = (el, up, within, depth) => {
      if (depth > 400) {
        cut = true;
        return;
      }
      for (const kid of children(el)) {
        if (spent()) return;
        if (kid.nodeType === 3) {
          if (interactiveOnly || within || !clean(kid.data)) continue;
          const style = styleOf(el);
          if (style.visibility !== 'visible' || !plain(style)) continue;
          if (flow && flow.up === up && flow.words.length < 1000) flow.words += kid.data;
          else {
            entries.push(flow = { up, el, words: kid.data, seen: place(el) === '' });
          }
        } else if (isElement(kid)) {
          visit(kid, up, within, depth + 1);
        }
      }
    };
    const visit = (el, up, within, depth) => {
      const tag = tagOf(el);
      if (UNSEEN.has(tag)) return;
      const style = styleOf(el);
      if (style.display === 'none') return;
      if ((attr(el, 'aria-hidden') === 'true' || has(el, 'inert')) && tag !== 'body') return;
      const shown = style.visibility === 'visible' && rectsOf(el).length > 0;
      if (FRAMES.has(tag)) {
        if (!shown || el.clientWidth < 3 || el.clientHeight < 3) return;
        const inner = inside(el);
        const title = attr(el, 'title') ? ` ${quote(attr(el, 'title'), 60)}` : '';
        const body = inner && bodyOf(inner);
        if (!body) {
          add({ up, el, line: `frame${title} from ${short(siteOf(el), 80)}, whose content cannot be read`, seen: place(el) === '' });
          return;
        }
        enter(body, add({ up, el, line: `frame${title}`, holds: true }), false, depth + 1);
        flow = null;
        return;
      }
      const apart = !style.display.startsWith('inline') && style.display !== 'contents';
      if (apart) flow = null;
      const kind = role(el);
      let acts = INTERACTIVE.has(kind);
      let called = null;
      if (!acts && !within && shown && !LANDMARKS.has(kind) && tag !== 'label' && tag !== 'body' && tag !== 'html') {
        const above = parentOf(el);
        const pointed = style.cursor === 'pointer' && above && styleOf(above).cursor !== 'pointer';
        if (pointed || has(el, 'onclick') || (has(el, 'tabindex') && el.tabIndex >= 0)) {
          called = name(el, 'clickable');
          acts = !!clean(called) && kind !== 'heading';
        }
      }
      if (shown && acts) {
        const type = INTERACTIVE.has(kind) ? kind : 'clickable';
        const where = place(el);
        const core = `${type} ${quote(called ?? name(el, kind), 120)}${valueOf(el, kind)}${states(el, kind)}`
          + `${type === 'link' ? leadsTo(el) : ''}`;
        const own = add({ up, el, core, line: `${core}${where ? ` (${where})` : ''}`, ref: true, seen: !where });
        if (!FIELDS.has(tag) && !editing(el)) enter(el, own, true, depth);
        flow = null;
        return;
      }
      let to = up;
      if (!within && shown) {
        if (kind === 'heading') {
          const text = name(el, kind);
          const where = place(el);
          if (clean(text)) {
            const level = /^h[1-6]$/.test(tag) ? tag[1] : attr(el, 'aria-level') || '2';
            const core = `heading ${short(level, 2)} ${quote(text, 160)}`;
            add({ up, el, core, line: `${core}${where ? ` (${where})` : ''}`, seen: !where });
            enter(el, up, true, depth);
            return;
          }
        } else if (SPOKEN.has(kind)) {
          const text = said(el, 300);
          if (text) add({ up, el, line: `${kind} ${quote(text, 300)}`, seen: place(el) === '' });
          enter(el, up, true, depth);
          return;
        } else if (LANDMARKS.has(kind)) {
          const text = clean(name(el, kind));
          if (text || !NAMED_LANDMARKS.has(kind)) {
            to = add({ up, el, line: `${kind}${text ? ` ${quote(text, 80)}` : ''}`, holds: true });
          }
        } else if (kind === 'image' && !interactiveOnly) {
          const text = name(el, kind);
          if (clean(text)) add({ up, el, line: `image ${quote(text, 120)}`, seen: place(el) === '' });
          return;
        }
      }
      if (tag === 'svg' || tag === 'textarea' || tag === 'select' || tag === 'img') return;
      enter(el, to, within, depth);
      if (apart || to !== up) flow = null;
    };
    const body = bodyOf(document);
    if (body) visit(body, null, false, 0);
    for (const entry of entries) {
      if (entry.words !== undefined) entry.line = entry.core = `text ${quote(entry.words, 1200)}`;
    }
    return { entries, cut };
  };

  // What the page was at one look, by element: `cores` holds each thing told
  // of it.
  const noted = ({ entries }, interactiveOnly) => {
    const things = new Map();
    for (const { el, core, ref } of entries) {
      const own = things.get(el);
      if (own) own.push({ core, ref });
      else things.set(el, [{ core, ref }]);
    }
    return { things, interactiveOnly };
  };
  // The lines on what is new, changed or gone since `before`, what is on
  // screen first when there is no room for all.
  const compared = (before, { entries }, room) => {
    const seen = new Map();
    const news = [];
    for (const entry of entries) {
      const at = seen.get(entry.el) || 0;
      seen.set(entry.el, at + 1);
      const old = (before.things.get(entry.el) || [])[at];
      if (!old || old.core !== entry.core) news.push({ entry, sign: old ? '~' : '+' });
    }
    const gone = new Map();
    for (const [el, own] of before.things) {
      for (const { core } of own.slice(seen.get(el) || 0)) gone.set(core, (gone.get(core) || 0) + 1);
    }
    // A page that draws a part anew says the same again. Only what can be
    // acted on is told then, for its ref is a new one.
    const told = news.filter(one => {
      const left = one.sign === '+' && gone.get(one.entry.core);
      if (!left) return true;
      gone.set(one.entry.core, left - 1);
      one.sign = '~';
      return !!one.entry.ref;
    });
    let truncated = false;
    const take = line => {
      const fits = line.length < room;
      if (fits) room -= line.length + 1;
      else truncated = true;
      return fits;
    };
    for (const on of [true, false]) {
      for (const one of told) {
        if (truncated || !!one.entry.seen !== on) continue;
        const own = one.entry.ref ? number(one.entry.el) : null;
        const line = `${one.sign} ${own === null ? '' : `[e${own}] `}${one.entry.line}`;
        if (take(line)) one.line = line;
      }
    }
    const lines = told.filter(one => one.line).map(one => one.line);
    let changed = told.length;
    for (const [core, count] of gone) {
      changed += count;
      for (let at = 0; at < count && !truncated; at++) if (take(`- ${core}`)) lines.push(`- ${core}`);
    }
    return { lines, changed, truncated };
  };

  const pageHints = () => {
    const host = (location.hostname || '').toLowerCase();
    let hasCaptcha = false;
    let hasFileInput = false;
    let hasPaymentForm = false;
    for (const root of roots()) {
      if (!hasCaptcha && matchesIn(root, 'iframe[src*="recaptcha"],iframe[src*="hcaptcha"],iframe[src*="challenges.cloudflare.com"],iframe[src*="arkoselabs"],[class*="g-recaptcha"],[class*="h-captcha"],[class*="cf-turnstile"],[data-sitekey]').length > 0) {
        hasCaptcha = true;
      }
      if (!hasFileInput && matchesIn(root, 'input[type="file"]').length > 0) {
        hasFileInput = true;
      }
      if (!hasPaymentForm && matchesIn(root, 'input[autocomplete^="cc-"],iframe[src*="stripe"],iframe[src*="midtrans"],iframe[src*="xendit"],iframe[src*="adyen"],iframe[src*="braintree"]').length > 0) {
        hasPaymentForm = true;
      }
      if (hasCaptcha && hasFileInput && hasPaymentForm) break;
    }
    let pageKind = 'generic';
    if (host.includes('google.') && location.pathname.startsWith('/maps')) pageKind = 'maps';
    else if (['mail.google.com', 'outlook.live.com', 'outlook.office.com', 'mail.proton.me', 'mail.yahoo.com'].includes(host)) pageKind = 'webmail';
    else if (/(?:instagram|x|twitter|tiktok|facebook|youtube|threads)\./.test(host)) pageKind = 'social';
    else if (hasPaymentForm || /checkout|payment|pay\b|billing|cart/.test(location.pathname.toLowerCase())) pageKind = 'checkout';
    return {
      has_captcha_widget: hasCaptcha,
      has_file_input: hasFileInput,
      has_payment_form: hasPaymentForm,
      page_kind: pageKind,
    };
  };

  // The last look of each session, the latest asked last.
  const MAX_LOOKS = 8;
  const looks = new Map();
  const snapshot = ({ first: from, interactiveOnly, maxChars, session, changesOnly }) => {
    // Another tab may have used the numbers after this page's own.
    next = from;
    forgetGone();
    const { entries, cut } = gather(interactiveOnly);
    const before = looks.get(session);
    const finish = (text, truncated, changes) => {
      known = Math.max(known, next);
      const scroller = scrollerOf(document);
      return {
        title: short(titleIn(document), 200), text, truncated, changes_only: changes, next,
        hints: pageHints(),
        viewport: { width: innerWidth, height: innerHeight, scroll_y: Math.round(scrollY),
          page_height: scroller ? scroller.scrollHeight : 0 },
      };
    };
    const keepLook = () => {
      looks.delete(session);
      // A look that was cut short would make the rest of the page seem new.
      if (cut) return;
      looks.set(session, noted({ entries }, interactiveOnly));
      if (looks.size > MAX_LOOKS) looks.delete(looks.keys().next().value);
    };
    if (changesOnly && !cut && before && before.interactiveOnly === interactiveOnly) {
      const { lines, truncated } = compared(before, { entries }, maxChars);
      // What was left out is still to be told the next time.
      if (!truncated) keepLook();
      return finish(lines.join('\n'), truncated, true);
    }
    keepLook();

    // What is on screen first, then the rest from the top; a container only
    // with something in it.
    const width = entry => {
      let depth = 0;
      for (let up = entry.up; up; up = up.up) depth += 1;
      entry.depth = Math.min(depth, 12);
      return entry.depth * 2 + entry.line.length + (entry.ref ? 7 : 0) + 1;
    };
    let room = maxChars;
    const playing = media().filter(line => {
      const fits = line.length < room;
      if (fits) room -= line.length + 1;
      return fits;
    });
    let full = false;
    const keep = entry => {
      if (entry.kept) return;
      const taken = [];
      let cost = 0;
      for (let at = entry; at && !at.kept; at = at.up) {
        taken.push(at);
        cost += width(at);
      }
      if (cost > room) {
        full = true;
        return;
      }
      room -= cost;
      for (const at of taken) at.kept = true;
    };
    for (const entry of entries) if (entry.seen) keep(entry);
    for (const entry of entries) if (!entry.seen && !entry.holds && !full) keep(entry);
    const lines = playing;
    for (const entry of entries) {
      if (!entry.kept) continue;
      const own = entry.ref ? number(entry.el) : null;
      lines.push(`${'  '.repeat(entry.depth)}${own === null ? '' : `[e${own}] `}${entry.line}`);
    }
    return finish(lines.join('\n'), cut || full, false);
  };

  // ---- What an act changed ----

  const WATCHED = ['class', 'hidden', 'open', 'disabled', 'href', 'src', 'value', 'checked', 'aria-expanded',
    'aria-hidden', 'aria-checked', 'aria-selected', 'aria-pressed', 'aria-disabled', 'aria-label', 'aria-current'];
  // How the page was before the act, and when it last stirred since.
  let marked = null;
  const unmark = () => {
    if (marked) marked.watcher.disconnect();
    marked = null;
  };
  const mark = () => {
    unmark();
    const look = gather(false);
    const own = { look: look.cut ? null : noted(look, false), stirred: null, at: performance.now() };
    own.watcher = new MutationObserver(() => {
      own.stirred = performance.now();
      // Nobody came back for it.
      if (own.stirred - own.at > 30000 && marked === own) unmark();
    });
    for (const root of roots()) {
      own.watcher.observe(root, { subtree: true, childList: true, characterData: true, attributeFilter: WATCHED });
    }
    marked = own;
    return {};
  };
  // How long the page has rested, or null when it never stirred.
  const rest = () => {
    if (!marked) throw failure('stale');
    return { rested: marked.stirred === null ? null : Math.round(performance.now() - marked.stirred) };
  };
  const changes = ({ first: from, maxChars }) => {
    if (!marked) throw failure('stale');
    next = Math.max(next, from);
    const before = marked.look;
    unmark();
    const now = before && gather(false);
    if (!now || now.cut) return { text: '', changed: 0, truncated: false, compared: false, next };
    const { lines, changed, truncated } = compared(before, now, maxChars);
    known = Math.max(known, next);
    return { text: lines.join('\n'), changed, truncated, compared: true, next };
  };

  // ---- Text ----

  const ASIDE = new Set(['nav', 'aside', 'footer']);
  const ASIDE_ROLES = new Set(['navigation', 'complementary', 'contentinfo', 'search', 'dialog', 'alertdialog', 'banner']);
  // What a page calls the parts that are not its text.
  const EXTRA = new Set(['ad', 'ads', 'adv', 'advert', 'adverts', 'advertisement', 'adsense', 'sponsor', 'sponsored',
    'promo', 'promoted', 'promotion', 'related', 'recommend', 'recommended', 'recommendation', 'recommendations',
    'cookie', 'cookies', 'consent', 'gdpr', 'newsletter', 'subscribe', 'share', 'sharing', 'social', 'comments',
    'disqus', 'breadcrumb', 'breadcrumbs', 'sidebar', 'popular', 'trending', 'taboola', 'outbrain', 'popup', 'menu',
    'navbar', 'footer', 'iklan', 'terkait', 'rekomendasi', 'terpopuler', 'juga']);
  // Never the text itself, however much longer than it they are.
  const NEVER = new Set(['comments', 'commentlist', 'komentar', 'disqus', 'cookie', 'cookies', 'consent', 'gdpr']);
  const called = (el, set) => `${attr(el, 'class') || ''} ${attr(el, 'id') || ''}`.replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase()
    .split(/[^a-z]+/).some(word => set.has(word));
  // The part of a page that is its main text: where the long runs of words
  // that are no links are. Null when there is too little of it to be sure.
  const mainText = root => {
    const started = performance.now();
    const seen = new Map();
    let nodes = 0;
    let over = false;
    let run = { all: 0, linked: 0 };
    const titles = [];
    const stop = block => {
      if (run.all >= 60 && run.linked < run.all * 0.4) block.own += run.all;
      block.all += run.all;
      block.linked += run.linked;
      run = { all: 0, linked: 0 };
    };
    const walk = (el, block, linked) => {
      for (const kid of children(el)) {
        nodes += 1;
        if (nodes > MAX_NODES || (nodes % 128 === 0 && performance.now() - started > BUDGET_MS)) over = true;
        if (over) return;
        if (kid.nodeType === 3) {
          const { length } = clean(kid.data);
          run.all += length;
          if (linked) run.linked += length;
          continue;
        }
        if (!isElement(kid)) continue;
        const tag = tagOf(kid);
        if (UNSEEN.has(tag) || FIELDS.has(tag) || FRAMES.has(tag) || tag === 'svg') continue;
        const style = styleOf(kid);
        if (style.display === 'none' || style.visibility === 'hidden') continue;
        const link = tag === 'a' && has(kid, 'href');
        if (link) block.links += 1;
        if (style.display.startsWith('inline') || style.display === 'contents') {
          walk(kid, block, linked || link);
          continue;
        }
        stop(block);
        const kind = role(kid);
        const own = { el: kid, tag, up: block, kids: [], own: 0, all: 0, linked: 0, links: 0, title: tag === 'h1',
          aside: ASIDE.has(tag) || ASIDE_ROLES.has(kind), main: tag === 'main' || kind === 'main',
          fixed: style.position === 'fixed', extra: called(kid, EXTRA), never: called(kid, NEVER) };
        seen.set(kid, own);
        block.kids.push(own);
        if (tag === 'h1') titles.push(own);
        walk(kid, own, linked || link);
        stop(own);
        for (const key of ['all', 'linked', 'links']) block[key] += own[key];
        block.title ||= own.title;
        block.main ||= own.main;
      }
    };
    const top = { el: root, tag: tagOf(root), up: null, kids: [], own: 0, all: 0, linked: 0, links: 0 };
    walk(root, top, false);
    stop(top);
    if (over) return null;
    // First what there is in all, then again without what is beside the text.
    const add = (block, leaves) => {
      block.good = block.own;
      for (const kid of block.kids) if (!leaves(kid)) block.good += add(kid, leaves);
      return block.good;
    };
    const beside = block => block.aside && !(block.tag !== 'aside' && block.title);
    const total = add(top, beside);
    if (total < 200) return null;
    const dropped = new Set();
    const lists = new Set();
    const leaves = block => {
      const small = !block.title && !['main', 'article', 'body'].includes(block.tag);
      const list = ['ul', 'ol', 'div', 'section'].includes(block.tag) && block.links > 1 && block.linked > block.all * 0.6;
      // What lies over the page goes as soon as there is a text below it.
      const more = block.never ? !block.main
        : (block.extra || block.fixed) && (block.good < total * 0.4 || (block.fixed && !block.main && total - block.good >= 200));
      const goes = beside(block) || (small && (more || (list && block.good < total * 0.1)));
      if (goes) dropped.add(block.el);
      if (goes && (beside(block) || block.links > 1)) lists.add(block.el);
      return goes;
    };
    // A part's own share is asked before it is counted anew.
    const again = block => {
      const kept = block.kids.filter(kid => !leaves(kid));
      block.good = block.own;
      for (const kid of kept) block.good += again(kid);
      block.kids = kept;
      return block.good;
    };
    const kept = again(top);
    if (kept < 200) return null;
    let main = top;
    for (const wanted of ['main', 'article']) {
      const pick = block => {
        const named = block.tag === wanted || (wanted === 'main' && attr(block.el, 'role') === 'main');
        return named && block.good >= kept * 0.6 ? block : block.kids.map(pick).find(Boolean);
      };
      main = pick(main) || main;
    }
    for (;;) {
      const inner = main.kids.find(kid => ['div', 'section', 'article', 'main'].includes(kid.tag) && kid.good >= main.good * 0.9);
      if (!inner) break;
      main = inner;
    }
    // A title that stands apart from its text is told with it.
    const under = (block, test) => {
      for (let at = block; at; at = at.up) if (test(at)) return true;
      return false;
    };
    const shown = titles.filter(one => !under(one, at => dropped.has(at.el)));
    const apart = shown.some(one => under(one, at => at === main)) ? null : shown.at(-1);
    return { root: main.el, dropped, lists, title: apart ? apart.el : null };
  };

  const text = ({ selector, maxChars, article, quiet, framed }) => {
    const root = selector === null ? bodyOf(document) : find({ selector });
    // A frame hardly to be seen has nothing to say to the person either.
    const small = framed && (innerWidth < 100 || innerHeight < 50);
    if (!root || small) return { title: short(titleIn(document), 200), text: '', truncated: false, article: false, media: [], frames: 0 };
    const main = article ? mainText(root) : null;
    const left = el => !!main && main.dropped.has(el);
    const started = performance.now();
    const playing = selector === null && !quiet ? media() : [];
    const blocks = [];
    let frames = 0;
    let size = 0;
    let nodes = 0;
    let cut = false;
    let run = '';
    let prefix = '';
    const flush = () => {
      const line = run.split('\n').map(part => clean(part).replace(/(?:\s*\|)+$/, '')).filter(Boolean).join('\n');
      run = '';
      if (!line) return;
      const whole = prefix + line;
      prefix = '';
      size += whole.length + 2;
      blocks.push(whole);
      if (size > maxChars) cut = true;
    };
    const go = (el, list) => {
      const mute = styleOf(el).visibility !== 'visible';
      for (const kid of children(el)) {
        nodes += 1;
        if (nodes > MAX_NODES || (nodes % 128 === 0 && performance.now() - started > BUDGET_MS)) cut = true;
        if (cut) return;
        if (kid.nodeType === 3) run += mute ? '' : kid.data.replace(/\s+/g, ' ');
        else if (isElement(kid)) {
          // Left alone, the heading of a list that is not told says nothing.
          const after = main && /^h[2-6]$/.test(tagOf(kid)) ? kid.nextElementSibling : null;
          if (!(after && main.lists.has(after))) visit(kid, list);
        }
      }
    };
    const visit = (el, list) => {
      const tag = tagOf(el);
      if (UNSEEN.has(tag) || FIELDS.has(tag) || list > 60 || left(el)) return;
      const style = styleOf(el);
      if (style.display === 'none') return;
      // Shown as dots, like a password.
      if (!plain(style)) return;
      if (tag === 'br') {
        run += '\n';
        return;
      }
      if (tag === 'img' || tag === 'svg') {
        const own = clean(attr(el, 'alt') || attr(el, 'aria-label'));
        if (own) run += ` [image: ${short(own, 120)}] `;
        return;
      }
      if (FRAMES.has(tag)) {
        if (el.clientWidth < 3 || el.clientHeight < 3) return;
        flush();
        const inner = inside(el);
        const body = inner && bodyOf(inner);
        if (body) go(body, list);
        else if (!main) {
          frames += 1;
          run += `[frame from ${short(siteOf(el), 80)}, whose content cannot be read]`;
        }
        flush();
        return;
      }
      const inline = style.display.startsWith('inline') || style.display === 'contents';
      if (inline) {
        const apart = style.display.startsWith('inline-');
        if (apart) run += ' ';
        go(el, list);
        if (apart) run += ' ';
        return;
      }
      if (style.display === 'table-cell') {
        go(el, list);
        run += ' | ';
        return;
      }
      flush();
      const heading = /^h([1-6])$/.exec(tag);
      if (heading) prefix = `${'#'.repeat(Number(heading[1]))} `;
      else if (tag === 'li') prefix = `${'  '.repeat(Math.min(list, 6))}- `;
      else if (tag === 'blockquote') prefix = '> ';
      if (tag === 'pre') {
        const code = String(el.innerText || '').slice(0, maxChars).replace(/\n+$/, '');
        if (code) {
          blocks.push(`\`\`\`\n${code}\n\`\`\``);
          size += code.length + 9;
          if (size > maxChars) cut = true;
        }
      } else go(el, tag === 'ul' || tag === 'ol' ? list + 1 : list);
      flush();
      if (heading || tag === 'li' || tag === 'blockquote') prefix = '';
    };
    // A list's own items stand at the margin.
    if (main && main.title) visit(main.title, -1);
    const from = main ? main.root : root;
    if (tagOf(from) === 'body') go(from, -1);
    else visit(from, -1);
    flush();
    let whole = blocks.join('\n\n').replace(/\n\n(?=\s*- )/g, '\n');
    if (whole.length > maxChars) {
      cut = true;
      whole = whole.slice(0, maxChars);
      if (/[\ud800-\udbff]$/.test(whole)) whole = whole.slice(0, -1);
    }
    return { title: short(titleIn(document), 200), text: whole, truncated: cut, article: !!main, media: playing, frames };
  };

  // ---- Links ----

  const MAX_LINK_CHARS = 4000;
  const MAX_LINKS_CHARS = 100000;
  const ROUTE = /^#[!/]/;
  // Where a link leads, or null when it stays on its own page. What follows
  // the # can be a page of its own in an app that draws its pages itself.
  const linkOf = el => {
    try {
      const url = new URL(attr(el, 'href'), baseOf(el));
      if (!/^https?:$/.test(url.protocol)) return null;
      const here = new URL(viewOf(el).location.href);
      const [to, from] = [url, here].map(one => one.href.slice(0, one.href.length - one.hash.length));
      return to === from && !(ROUTE.test(url.hash) && url.hash !== here.hash) ? null : url.href;
    } catch {
      return null;
    }
  };
  const links = ({ limit }) => {
    const started = performance.now();
    const found = new Map();
    let nodes = 0;
    let size = 0;
    let truncated = false;
    let full = false;
    const visit = (el, depth) => {
      if (full) return;
      nodes += 1;
      if (depth > 400 || nodes > MAX_NODES || (nodes % 128 === 0 && performance.now() - started > BUDGET_MS)) {
        truncated = true;
        full = depth <= 400;
        return;
      }
      const tag = tagOf(el);
      if (UNSEEN.has(tag)) return;
      if ((attr(el, 'aria-hidden') === 'true' || has(el, 'inert')) && tag !== 'body') return;
      if (styleOf(el).display === 'none') return;
      if (tag === 'a' && has(el, 'href') && rendered(el)) {
        const url = linkOf(el);
        if (url === null || found.get(url)) return;
        if (!found.has(url)) {
          full = found.size >= limit || size + url.length > MAX_LINKS_CHARS;
          if (full || url.length > MAX_LINK_CHARS) {
            truncated = true;
            return;
          }
          size += url.length;
        }
        // The same address again can bring the words that a picture lacked.
        found.set(url, short(lined(el, 400)[0] || name(el, 'link'), 200));
        return;
      }
      const inner = inside(el);
      if (inner && (!bodyOf(inner) || !rendered(el) || el.clientWidth < 3 || el.clientHeight < 3)) return;
      for (const kid of inner ? [bodyOf(inner)] : children(el)) if (isElement(kid)) visit(kid, depth + 1);
    };
    const body = bodyOf(document);
    if (body) visit(body, 0);
    return { links: Array.from(found, ([url, text]) => ({ text, url })), truncated };
  };

  // ---- Waiting ----

  let lastLoad = performance.now();
  let watching = null;
  const watch = () => {
    if (watching) return;
    const heard = list => {
      for (const entry of list) lastLoad = Math.max(lastLoad, entry.responseEnd || entry.startTime);
    };
    lastLoad = 0;
    heard(performance.getEntriesByType('resource'));
    watching = new PerformanceObserver(list => heard(list.getEntries()));
    watching.observe({ type: 'resource' });
  };
  const state = () => {
    watch();
    const done = readyOf(document) === 'complete';
    return { title: short(titleIn(document), 200), ready_state: readyOf(document),
      idle_ms: done ? Math.max(0, Math.round(performance.now() - lastLoad)) : 0, media: media() };
  };
  const present = ({ selector, text: wanted }) => {
    let attached = true;
    let found = true;
    if (selector !== null) {
      const all = everywhere(selector);
      attached = all.length > 0;
      found = all.some(rendered);
    }
    if (found && wanted !== null) {
      const needle = clean(wanted).toLowerCase();
      const whole = text({ selector: null, maxChars: 400000, quiet: true });
      found = !!needle && clean(whole.text).toLowerCase().includes(needle);
    }
    return { found, attached };
  };

  // ---- The pointer ----

  const pause = ms => new Promise(done => setTimeout(done, ms));
  // A page that is not drawn has no frames to wait for, and its timers are held
  // back for a second and later for a minute. Nothing moves in it either: the
  // turn that lets its own handlers run is all it needs.
  const tick = () => (hiddenOf(document) && globalThis.scheduler?.postTask
    ? scheduler.postTask(() => {})
    : Promise.race([new Promise(done => requestAnimationFrame(done)), pause(60)]));
  const deepest = (x, y) => {
    let root = document;
    let at = null;
    for (let depth = 0; depth < 32; depth++) {
      const found = hitIn(root, x, y);
      if (!found || found === at) break;
      at = found;
      const inner = inside(at);
      if (inner) {
        const corner = cornerOf(at);
        x -= corner.x;
        y -= corner.y;
        root = inner;
      } else if (shadowOf(at)) root = shadowOf(at);
      else break;
    }
    return at;
  };
  const belongs = (hit, el) => {
    for (let at = hit, depth = 0; at && depth < 1000; at = parentOf(at), depth++) {
      if (at === el || (tagOf(at) === 'label' && at.control === el)) return true;
    }
    return false;
  };
  // Tag, id and class only: enough to see what is in the way, and no text.
  const describe = el => {
    const safe = word => String(word || '').replace(/[^\w-]/g, '').slice(0, 40);
    const id = safe(attr(el, 'id'));
    const kind = safe((attr(el, 'class') || '').trim().split(/\s+/)[0]);
    return `${safe(tagOf(el))}${id ? `#${id}` : ''}${kind ? `.${kind}` : ''}`;
  };
  const POINTS = [[0.5, 0.5], [0.25, 0.5], [0.75, 0.5], [0.5, 0.2], [0.5, 0.8], [0.1, 0.1], [0.9, 0.9]];
  // Looks for `el` below the pointer at a few points of `part`.
  const probe = ({ left, top, right, bottom }, reached) => {
    let cover = null;
    if (right - left < 1 || bottom - top < 1) return { cover };
    for (const [across, down] of POINTS) {
      const at = { x: left + (right - left) * across, y: top + (bottom - top) * down };
      const hit = deepest(at.x, at.y);
      if (hit && reached(hit)) return { at };
      cover ??= hit;
    }
    return { cover };
  };
  // A point of the element that a pointer would really reach.
  const reach = el => {
    const { x, y } = offset(el);
    const seen = sight().around(el);
    let cover = null;
    for (const { left, top, right, bottom } of Array.from(rectsOf(el)).slice(0, 8)) {
      const found = probe(common(seen, { left: left + x, top: top + y, right: right + x, bottom: bottom + y }), hit => belongs(hit, el));
      if (found.at) return found;
      cover ??= found.cover;
    }
    return { cover };
  };
  // Whether what was hit within a list lies over it, as a dialog and the shade
  // behind it do, and is no part of what the list shows.
  const over = (hit, list, el, seen) => {
    const own = new Set();
    for (let at = el, depth = 0; at && depth < 1000; at = parentOf(at), depth++) own.add(at);
    // Placed freely, a layer over a whole page is taken for such a shade. In
    // a smaller list it may as well be the item now shown.
    const page = seen.right - seen.left >= innerWidth * 0.9 && seen.bottom - seen.top >= innerHeight * 0.9;
    const covers = ({ left, top, right, bottom }) => left <= seen.left + 1 && top <= seen.top + 1
      && right >= seen.right - 1 && bottom >= seen.bottom - 1;
    for (let at = hit, depth = 0; at && at !== list && !own.has(at) && depth < 1000; at = parentOf(at), depth++) {
      if (onTop(at) || attr(at, 'aria-modal') === 'true' || ['dialog', 'alertdialog'].includes(role(at))) return true;
      const { position } = styleOf(at);
      if (position === 'fixed' || (position === 'absolute' && page && covers(seat(at)))) return true;
    }
    return false;
  };
  // The list that keeps the element out of sight, null when none does; what
  // lies over the list itself; and `shut` when nothing shows of the list.
  const kept = el => {
    const look = sight();
    const edge = look.hides(el);
    if (!edge || !edge.by) return null;
    const seen = look.below(edge.by);
    const { at, cover } = probe(seen, hit => belongs(hit, edge.by) && !over(hit, edge.by, el, seen));
    return { edge, look, cover: at ? null : cover, shut: !at && !cover };
  };
  // A pointer cannot get there, but the element can still be told of a click.
  const outOfSight = el => {
    const list = kept(el);
    if (!list) return null;
    if (list.cover) throw failure('covered', { by: describe(list.cover) });
    const { left, top, right, bottom } = seat(el);
    aimed = { el, at: { x: (left + right) / 2, y: (top + bottom) / 2 } };
    return { ...aimed.at, out: true, shut: list.shut };
  };
  const aim = async ({ target, hover }) => {
    let el = find(target);
    if (!rendered(el)) {
      const label = labelsOf(el).find(rendered);
      if (!label) throw refused('That element is not visible on the page.');
      el = label;
    }
    if (!hover && disabled(el)) throw failure('disabled');
    const opens = tagOf(el) === 'label' && el.control ? el.control : el;
    if (!hover && tagOf(opens) === 'input' && typeOf(opens) === 'file') {
      throw refused('That opens a window to choose a file, which only the person can do.');
    }
    if (!innerWidth || !innerHeight) {
      // A page never shown yet has no size to find a point in.
      aimed = { el, at: { x: 0, y: 0 } };
      return { x: 0, y: 0, pinched: true };
    }
    let place = reach(el);
    if (!place.at) {
      el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    }
    // Still moving, or something still leaving from in front of it. A page can
    // also put a list back where it was once it hears that it was scrolled.
    let last = '';
    let rested = 0;
    for (let turn = 0; turn < 12; turn++) {
      const rect = rectOf(el);
      const now = [rect.left, rect.top, rect.width, rect.height].map(Math.round).join();
      place = reach(el);
      if (now !== last) rested = 0;
      else if (place.at || (!place.cover && (rested += 1) > 3)) break;
      last = now;
      await tick();
    }
    if (!alive(el)) throw failure('stale');
    const out = place.at ? null : outOfSight(el);
    if (out) return out;
    if (!place.at) throw failure('covered', { by: place.cover ? describe(place.cover) : 'the edge of the page' });
    aimed = { el, at: place.at };
    return { x: place.at.x, y: place.at.y, pinched: !!globalThis.visualViewport && visualViewport.scale !== 1 };
  };
  // The shown part of an element as shares of what is on screen, which hold
  // whatever the zoom and the screen's scale make of its pixels.
  const shares = el => {
    let { left, top, right, bottom } = rectOf(el);
    for (let depth = 0, at = el; depth < 16; depth++) {
      const view = viewOf(at);
      left = Math.max(left, 0);
      top = Math.max(top, 0);
      right = Math.min(right, view.innerWidth);
      bottom = Math.min(bottom, view.innerHeight);
      if (documentOf(at) === document || !view.frameElement) break;
      at = view.frameElement;
      const { x, y } = cornerOf(at);
      left += x;
      right += x;
      top += y;
      bottom += y;
    }
    const drawn = globalThis.visualViewport || { scale: 1, offsetLeft: 0, offsetTop: 0 };
    const share = (value, from, whole) => Math.min(Math.max(((value - from) * drawn.scale) / whole, 0), 1);
    const part = { left: share(left, drawn.offsetLeft, innerWidth), top: share(top, drawn.offsetTop, innerHeight),
      right: share(right, drawn.offsetLeft, innerWidth), bottom: share(bottom, drawn.offsetTop, innerHeight) };
    const seen = (part.right - part.left) * innerWidth >= 1 && (part.bottom - part.top) * innerHeight >= 1;
    return seen ? part : null;
  };
  // Brings an element on screen for its picture. One too large for it is
  // shown from its beginning.
  const frame = async ({ target }) => {
    const el = find(target);
    if (!rendered(el)) throw refused('That element is not visible on the page.');
    const { width, height } = rectOf(el);
    const from = (size, room) => (size > room ? 'start' : 'center');
    el.scrollIntoView({ block: from(height, innerHeight), inline: from(width, innerWidth), behavior: 'instant' });
    let part = null;
    let last = '';
    for (let turn = 0; turn < 12; turn++) {
      await tick();
      if (!alive(el)) throw failure('stale');
      part = shares(el);
      const now = JSON.stringify(part);
      if (now === last) break;
      last = now;
    }
    if (!part) throw refused('No part of that element can be brought on screen.');
    return part;
  };
  let aimed = null;
  // Said once more before the button goes down: hovering can open a menu.
  const still = () => {
    const hit = aimed && deepest(aimed.at.x, aimed.at.y);
    if (hit && belongs(hit, aimed.el)) return { ok: true };
    const out = aimed && alive(aimed.el) ? outOfSight(aimed.el) : null;
    if (out && !out.shut) return out;
    throw failure('covered', { by: hit ? describe(hit) : 'nothing' });
  };
  const ONWARD = /(?:^|[^a-z])(?:next|forward|right|more|berikut(?:nya)?|selanjutnya|lanjut|siguiente|suivante?|weiter|n\u00e4chste|pr\u00f3xim[oa]|avanti|volgende)(?![a-z])|\u6b21|\u4e0b\u4e00|\ub2e4\uc74c/;
  const BACKWARD = /(?:^|[^a-z])(?:prev|previous|left|sebelum(?:nya)?|anterior|pr\u00e9c\u00e9dente?|zur\u00fcck|vorherige|precedente|vorige)(?![a-z])|\u524d|\u4e0a\u4e00|\uc774\uc804/;
  // The control that moves the list on towards the element last aimed at, and
  // where that element leads.
  const beside = ({ first: from }) => {
    if (!aimed || !alive(aimed.el)) throw failure('stale');
    next = Math.max(next, from);
    const { el } = aimed;
    let link = null;
    for (let at = el; at && !link; at = parentOf(at)) if (tagOf(at) === 'a' && has(at, 'href')) link = linkOf(at);
    if (link && (link.length > 2000 || address(new URL(link)).includes('<hidden>'))) link = null;
    const list = kept(el);
    let control = null;
    if (list) {
      const { box, by } = list.edge;
      const rect = seat(el);
      const words = rect.right <= box.left + 1 || rect.bottom <= box.top + 1 ? BACKWARD : ONWARD;
      const shown = seat(by);
      let nearest = 120;
      let nodes = 0;
      const look = node => {
        if ((nodes += 1) > 4000 || !isElement(node) || UNSEEN.has(tagOf(node))) return;
        const kind = role(node);
        if (kind === 'button' || (kind === 'link' && !belongs(node, by))) {
          const called = [name(node, kind), attr(node, 'class'), attr(node, 'id')].filter(Boolean).join(' ')
            .replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase();
          if (!words.test(called) || node === el || disabled(node) || !rendered(node) || list.look.hides(node)) return;
          const { left, top, right, bottom } = common(shown, seat(node));
          const gap = Math.max(left - right, top - bottom, 0);
          if (gap < nearest) {
            nearest = gap;
            control = node;
          }
          return;
        }
        for (const kid of children(node)) look(kid);
      };
      for (let at = by, up = 0; at && !control && up < 6; at = parentOf(at), up++) {
        if (['body', 'html', 'main'].includes(tagOf(at))) break;
        look(at);
      }
    }
    const own = control ? number(control) : null;
    known = Math.max(known, next);
    return { control: own, link, next };
  };

  // The same without a pointer, for a page that is not on screen.
  const gesture = ({ button, double, hover }) => {
    if (!aimed || !alive(aimed.el)) throw failure('stale');
    const hit = deepest(aimed.at.x, aimed.at.y);
    const el = hit && belongs(hit, aimed.el) ? hit : aimed.el;
    const view = viewOf(el);
    const from = offset(el);
    const init = (detail, buttons) => ({ bubbles: true, cancelable: true, composed: true, view, detail,
      button, buttons, clientX: aimed.at.x - from.x, clientY: aimed.at.y - from.y });
    const pointer = (type, detail, buttons, more) => send(el, new view.PointerEvent(type,
      { ...init(detail, buttons), pointerId: 1, pointerType: 'mouse', isPrimary: true, ...more }));
    const mouse = (type, detail, buttons, more) => send(el, new view.MouseEvent(type, { ...init(detail, buttons), ...more }));
    const quiet = { bubbles: false, cancelable: false };
    pointer('pointerover', 0, 0, { button: -1 });
    pointer('pointerenter', 0, 0, { ...quiet, button: -1 });
    mouse('mouseover', 0, 0, { button: 0 });
    mouse('mouseenter', 0, 0, { ...quiet, button: 0 });
    pointer('pointermove', 0, 0, { button: -1 });
    mouse('mousemove', 0, 0, { button: 0 });
    if (hover) return { ok: true };
    const held = [1, 4, 2][button];
    for (let count = 1; count <= (double ? 2 : 1); count++) {
      pointer('pointerdown', 0, held);
      if (mouse('mousedown', count, held)) {
        let at = el;
        while (at && !(at.tabIndex >= 0 && at.focus)) at = parentOf(at);
        if (at) at.focus({ preventScroll: true });
      }
      if (button === 2) mouse('contextmenu', 0, 0);
      pointer('pointerup', 0, 0);
      mouse('mouseup', count, 0);
      if (button === 0) {
        // Following a link or ticking a box comes with the click itself.
        mouse('click', count, 0);
      } else mouse('auxclick', count, 0);
    }
    if (double && button === 0) mouse('dblclick', 2, 0);
    return { ok: true };
  };

  // ---- Dragging ----

  let dragged = null;
  const middle = el => {
    const { left, top, right, bottom } = seat(el);
    return { x: (left + right) / 2, y: (top + bottom) / 2 };
  };
  // Both ends of a drag, which a pointer can only make while both are in sight.
  const pair = async ({ from, to }) => {
    const [one, other] = [from, to].map(find);
    if (![one, other].every(rendered)) throw refused('One of the two is not visible on the page.');
    if (disabled(one)) throw failure('disabled');
    const script = () => {
      dragged = { one, other, from: middle(one), to: middle(other) };
      return { script: true };
    };
    if (!innerWidth || !innerHeight) return script();
    const look = () => [one, other].map(reach);
    let places = look();
    if (!places.every(place => place.at)) {
      for (const el of [other, one]) el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
      let last = '';
      for (let turn = 0; turn < 12; turn++) {
        const now = JSON.stringify([one, other].map(seat));
        places = look();
        if (now === last && (turn > 3 || places.every(place => place.at))) break;
        last = now;
        await tick();
      }
    }
    if (!alive(one) || !alive(other)) throw failure('stale');
    let far = false;
    for (const [at, el] of [one, other].entries()) {
      if (places[at].at) continue;
      const out = outOfSight(el);
      if (out) return { out: true };
      const rect = seat(el);
      if (rect.top >= 0 && rect.left >= 0 && rect.bottom <= innerHeight && rect.right <= innerWidth) {
        throw failure('covered', { by: places[at].cover ? describe(places[at].cover) : 'the edge of the page' });
      }
      // Past the edge of the view, because the other end is not. By itself it
      // can be brought there, which shows whether something lies over it.
      far = true;
      el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      let place = reach(el);
      for (let turn = 0; turn < 6 && !place.at; turn++) {
        await tick();
        place = reach(el);
      }
      if (!alive(one) || !alive(other)) throw failure('stale');
      if (!place.at && place.cover) throw failure('covered', { by: describe(place.cover) });
    }
    if (far) return script();
    dragged = { one, other, from: places[0].at, to: places[1].at };
    return { from: dragged.from, to: dragged.to, script: !!globalThis.visualViewport && visualViewport.scale !== 1 };
  };
  // The same without a pointer.
  const carry = async () => {
    if (!dragged || !alive(dragged.one) || !alive(dragged.other)) throw failure('stale');
    const { one, other, from, to } = dragged;
    const under = (point, el) => {
      const hit = deepest(point.x, point.y);
      return hit && belongs(hit, el) ? hit : el;
    };
    const tell = (el, kind, type, point, buttons, more) => {
      const view = viewOf(el);
      const corner = offset(el);
      return send(el, new view[kind](type, { bubbles: true, cancelable: true, composed: true, view, buttons,
        clientX: point.x - corner.x, clientY: point.y - corner.y, ...more }));
    };
    const finger = { pointerId: 1, pointerType: 'mouse', isPrimary: true };
    const held = under(from, one);
    tell(held, 'PointerEvent', 'pointerdown', from, 1, { ...finger, button: 0 });
    tell(held, 'MouseEvent', 'mousedown', from, 1, { button: 0, detail: 1 });
    let source = held;
    while (source && source.draggable !== true) source = parentOf(source);
    if (source) {
      const parcel = new (viewOf(source).DataTransfer)();
      parcel.effectAllowed = 'all';
      const more = { dataTransfer: parcel };
      if (tell(source, 'DragEvent', 'dragstart', from, 1, more)) {
        tell(source, 'PointerEvent', 'pointercancel', from, 0, finger);
        await tick();
        const target = under(to, other);
        tell(target, 'DragEvent', 'dragenter', to, 1, more);
        await tick();
        // A page takes a drop by refusing the browser's own way with it.
        const taken = !tell(target, 'DragEvent', 'dragover', to, 1, more);
        tell(target, 'DragEvent', taken ? 'drop' : 'dragleave', to, 0, more);
        await tick();
        if (alive(source)) tell(source, 'DragEvent', 'dragend', to, 0, more);
        return { dropped: taken };
      }
    }
    for (let step = 1; step <= 5; step++) {
      const point = { x: from.x + ((to.x - from.x) * step) / 5, y: from.y + ((to.y - from.y) * step) / 5 };
      const at = (step === 5 && under(to, other)) || deepest(point.x, point.y) || held;
      tell(at, 'PointerEvent', 'pointermove', point, 1, { ...finger, button: -1 });
      tell(at, 'MouseEvent', 'mousemove', point, 1);
      await tick();
    }
    const last = alive(other) ? under(to, other) : bodyOf(document);
    tell(last, 'PointerEvent', 'pointerup', to, 0, { ...finger, button: 0 });
    tell(last, 'MouseEvent', 'mouseup', to, 0, { button: 0, detail: 1 });
    return {};
  };

  // ---- Files ----

  let filed = null;
  const isFiles = el => tagOf(el) === 'input' && typeOf(el) === 'file';
  // The field may well be hidden behind a button of the page's own.
  const fileField = ({ target, count }) => {
    let el = find(target);
    if (tagOf(el) === 'label' && el.control) el = el.control;
    if (!isFiles(el)) {
      const held = Array.from(matchesIn(el, 'input')).filter(isFiles);
      if (held.length !== 1) throw refused('That is no file field. Give the selector of the input of type file, which may be hidden.');
      el = held[0];
    }
    if (disabled(el)) throw failure('disabled');
    if (count > 1 && !el.multiple) throw refused('That field takes one file only.');
    filed = el;
    return {};
  };
  const fileHeld = () => filed;
  const filesNow = () => {
    if (filed && alive(filed)) {
      const view = viewOf(filed);
      send(filed, new view.Event('input', { bubbles: true, composed: true }));
      send(filed, new view.Event('change', { bubbles: true, composed: true }));
    }
    return { files: filed && filed.files ? filed.files.length : 0 };
  };

  // ---- Writing ----

  const WRITTEN = new Set(['text', 'search', 'url', 'tel', 'email', 'password', 'number']);
  const SET = new Set(['date', 'time', 'datetime-local', 'month', 'week', 'color', 'range']);
  const CARET = new Set(['text', 'search', 'url', 'tel', 'password']);
  const isField = el => tagOf(el) === 'textarea' || (tagOf(el) === 'input' && (WRITTEN.has(typeOf(el)) || SET.has(typeOf(el))));
  const hostOf = el => {
    for (let up = parentOf(el); up && editing(up) && documentOf(up) === documentOf(el); up = parentOf(up)) el = up;
    return el;
  };
  const writable = el => {
    if (isField(el)) return el;
    if (editing(el)) return hostOf(el);
    if (tagOf(el) === 'label' && el.control && isField(el.control)) return el.control;
    const held = Array.from(el.querySelectorAll('input,textarea,[contenteditable]')).filter(found => isField(found) || editing(found));
    if (held.length === 1) return held[0];
    throw refused(tagOf(el) === 'select' ? 'That is a list of choices: use the select tool.' : 'That element takes no text.');
  };
  const active = () => {
    let at = activeOf(document);
    for (let depth = 0; at && depth < 32; depth++) {
      const deeper = (shadowOf(at) && shadowOf(at).activeElement) || (inside(at) && activeOf(inside(at)));
      if (!deeper) break;
      at = deeper;
    }
    return at;
  };
  const written = el => (isField(el) ? el.value : textOf(el));
  let field = null;
  // Whether the page was given the text, and whether it was in the field then:
  // an editor can take it over and empty the field at once, and a second
  // attempt would write it twice.
  let hearing = null;
  const hear = own => {
    if (hearing) hearing.abort();
    hearing = new AbortController();
    const listen = (type, heard) => viewOf(own.el).addEventListener(type, heard, { capture: true, signal: hearing.signal });
    listen('beforeinput', () => {
      own.heard = true;
    });
    listen('input', () => {
      own.heard = true;
      own.passed ||= written(own.el) !== own.before;
    });
  };
  const openField = async ({ target, clear }) => {
    let el = writable(find(target));
    if (disabled(el)) throw failure('disabled');
    if (el.readOnly || attr(el, 'aria-readonly') === 'true') throw refused('That field is read-only.');
    // Noted now, so that it stays a secret if the page shows it later.
    if (isField(el)) secret(el, '');
    el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
    el.focus({ preventScroll: true });
    await tick();
    const at = active();
    // Some fields hand the caret to another that opens over them.
    if (at && at !== el && (isField(at) || editing(at)) && !at.readOnly) el = isField(at) ? at : hostOf(at);
    const focused = active() === el;
    let insert = focused;
    let lost = false;
    if (isField(el)) {
      const type = tagOf(el) === 'textarea' ? 'text' : typeOf(el);
      if (SET.has(type)) insert = false;
      else if (clear) el.select();
      else if (CARET.has(type)) el.setSelectionRange(el.value.length, el.value.length);
      else if (el.value) {
        // Such a field never says where its caret is.
        insert = false;
        lost = true;
      }
    } else {
      const chosen = viewOf(el).getSelection();
      chosen.selectAllChildren(el);
      if (!clear) chosen.collapseToEnd();
      // Editors hear of a selection a moment later.
      await tick();
    }
    field = { el, clear, lost, before: written(el), heard: false, passed: false };
    hear(field);
    return { insert, empty: field.before === '', rich: !isField(el) };
  };
  const squeeze = value => value.replace(/[\s\u200b\ufeff]+/g, '');
  const outcome = given => {
    if (!field || !alive(field.el)) return { took: true, stayed: true, exact: false, heard: true };
    const { el, before, clear, heard, passed } = field;
    const now = written(el);
    const wanted = clear ? given : before + given;
    const exact = isField(el) ? now.replace(/\r\n?/g, '\n') === wanted.replace(/\r\n?/g, '\n') : squeeze(now) === squeeze(wanted);
    const stayed = exact || now !== before;
    return { took: stayed || passed, stayed, exact, heard };
  };
  // An editor that writes the text itself shows it a moment later.
  const settled = async given => {
    let told = outcome(given);
    for (let turn = 0; turn < 3 && told.heard && !told.took; turn++) {
      await tick();
      told = outcome(given);
    }
    hearing.abort();
    return told;
  };
  const took = ({ text: given }) => (field ? settled(given) : outcome(given));
  const VALUE = {
    input: Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value'),
    textarea: Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value'),
  };
  // Writes without a keyboard. The field's own setter is used, so a page that
  // watches its fields sees a change it did not make itself.
  const put = ({ text: given }) => {
    if (!field || !alive(field.el)) throw failure('stale');
    const { el, before, clear, lost } = field;
    const view = viewOf(el);
    hear(field);
    const insertable = !lost && !(isField(el) && tagOf(el) === 'input' && SET.has(typeOf(el)));
    if (insertable && active() === el) {
      const how = given ? 'insertText' : 'delete';
      if (given || clear) command(documentOf(el), how, false, given);
      const now = outcome(given);
      if (now.took || now.heard) {
        if (now.stayed && isField(el)) send(el, new view.Event('change', { bubbles: true }));
        return settled(given);
      }
    }
    if (!isField(el)) return settled(given);
    const about = { inputType: clear ? 'insertReplacementText' : 'insertText', data: given, bubbles: true, composed: true };
    if (send(el, new view.InputEvent('beforeinput', { ...about, cancelable: true }))) {
      VALUE[tagOf(el)].set.call(el, clear ? given : before + given);
      send(el, new view.InputEvent('input', about));
      send(el, new view.Event('change', { bubbles: true }));
    }
    return settled(given);
  };
  const submit = () => {
    if (!field || !alive(field.el)) throw failure('navigated');
    if (active() === field.el) return { key: true };
    const form = field.el.form || closest(field.el, 'form');
    if (!form) throw refused('The text is in the field, but there is no form to send.');
    HTMLFormElement.prototype.requestSubmit.call(form);
    return { key: false };
  };

  const select = ({ target, value, label }) => {
    let el = find(target);
    if (tagOf(el) === 'label' && el.control) el = el.control;
    if (tagOf(el) !== 'select') throw refused('That is not a plain list of choices. Click it, then click the choice.');
    if (disabled(el)) throw failure('disabled');
    const options = Array.from(el.options);
    const wanted = clean(label).toLowerCase();
    const option = value !== null ? options.find(one => one.value === value)
      : options.find(one => clean(one.label).toLowerCase() === wanted) || options.find(one => wanted && clean(one.label).toLowerCase().includes(wanted));
    if (!option) throw refused('That list has no such choice.');
    if (option.disabled || (option.parentElement && option.parentElement.disabled)) throw failure('disabled');
    el.focus({ preventScroll: true });
    const changed = !option.selected;
    option.selected = true;
    if (changed) {
      const view = viewOf(el);
      send(el, new view.Event('input', { bubbles: true, composed: true }));
      send(el, new view.Event('change', { bubbles: true }));
    }
    return { took: option.selected, changed };
  };

  // ---- Scrolling ----

  const canScroll = (el, across) => {
    const room = across ? el.scrollWidth - el.clientWidth : el.scrollHeight - el.clientHeight;
    if (room < 2) return false;
    if (el === scrollerOf(documentOf(el))) return true;
    return /auto|scroll|overlay/.test(across ? styleOf(el).overflowX : styleOf(el).overflowY);
  };
  // Lists that only the page's own script is meant to move.
  const held = (el, across) => {
    const style = styleOf(el);
    const room = across ? el.scrollWidth - wideOf(el) : el.scrollHeight - tallOf(el);
    return room >= 2 && (across ? style.overflowX : style.overflowY) === 'hidden' && style.textOverflow !== 'ellipsis';
  };
  const scroll = async ({ target, direction, amount }) => {
    const across = direction === 'left' || direction === 'right';
    const by = direction === 'up' || direction === 'left' ? -amount : amount;
    const climb = el => {
      for (let at = el; at; at = parentOf(at)) if (canScroll(at, across)) return at;
      return null;
    };
    const from = target ? find(target) : null;
    let el = from && climb(from);
    if (!target) {
      const page = scrollerOf(document);
      el = page && canScroll(page, across) ? page : climb(deepest(innerWidth / 2, innerHeight / 2) || bodyOf(document));
    }
    const placeOf = one => (across ? one.scrollLeft : one.scrollTop);
    // Whether it moved, and whether the page then left it there.
    const move = async one => {
      const before = placeOf(one);
      one.scrollBy({ left: across ? by : 0, top: across ? 0 : by, behavior: 'instant' });
      if (Math.abs(placeOf(one) - before) < 1) return null;
      await tick();
      await tick();
      return { el: one, moved: Math.abs(placeOf(one) - before) >= 1 };
    };
    const lists = [];
    for (let at = from; at && at !== el; at = parentOf(at)) if (held(at, across)) lists.push(at);
    // One that hides the target goes before the page around it.
    const hiding = from && lists.length ? sight().hides(from) : null;
    const first = hiding && lists.includes(hiding.by) ? hiding.by : null;
    let done = null;
    for (const one of [first, el, ...lists]) if (one && !done) done = await move(one);
    el = done ? done.el : el || lists[0];
    if (!el) return { moved: false, at_end: true };
    const now = placeOf(el);
    const most = across ? el.scrollWidth - wideOf(el) : el.scrollHeight - tallOf(el);
    return { moved: !!done && done.moved, put_back: !!done && !done.moved, at_end: by > 0 ? now >= most - 2 : now <= 1,
      position: Math.round(now), most: Math.round(most) };
  };

  // ---- Google Maps structured extraction ----

  const mapsExtract = async ({ mode, maxResults }) => {
    const limit = Math.max(1, Math.min(25, maxResults || 10));
    const feed = document.querySelector('div[role="feed"]');
    if (mode === 'places') {
      if (feed) {
        for (let step = 0; step < 3; step++) {
          const cards = matchesIn(feed, 'a[href*="/maps/place/"],div[role="article"]');
          if (cards.length >= limit) break;
          feed.scrollBy({ top: 700, behavior: 'instant' });
          await pause(220);
        }
      }
      const seen = new Set();
      const rawPlaces = [];
      const root = feed || document.querySelector('div[role="main"]') || bodyOf(document);
      if (root) {
        const anchors = Array.from(matchesIn(root, 'a[href*="/maps/place/"]'));
        for (const anchor of anchors) {
          if (rawPlaces.length >= limit) break;
          const href = attr(anchor, 'href') || '';
          const card = closest(anchor, 'div[role="article"]') || parentOf(anchor) || anchor;
          const label = clean(attr(anchor, 'aria-label') || attr(card, 'aria-label') || '');
          const lines = lined(card, 500);
          const name = label || lines[0] || '';
          if (!name) continue;
          const key = `${name.toLowerCase()}|${href.slice(0, 120)}`;
          if (seen.has(key)) continue;
          seen.add(key);
          const star = card.querySelector('[role="img"][aria-label*="star" i],[role="img"][aria-label*="bintang" i],[aria-label*="reviews" i],[aria-label*="ulasan" i]');
          rawPlaces.push({
            name: short(name, 140),
            rating_label: star ? short(attr(star, 'aria-label') || '', 80) : '',
            lines: lines.slice(0, 8).map(l => short(l, 180)),
            maps_url: href.startsWith('http') ? href.slice(0, 500) : '',
          });
        }
        // Fallback for single-place detail pane
        if (rawPlaces.length === 0) {
          const h1 = root.querySelector('h1');
          if (h1 && clean(textOf(h1))) {
            rawPlaces.push({
              name: short(textOf(h1), 140),
              rating_label: '',
              lines: lined(root, 1200).slice(0, 12).map(l => short(l, 180)),
              maps_url: location.href.slice(0, 500),
            });
          }
        }
      }
      return { mode: 'places', title: short(titleIn(document), 200), raw_places: rawPlaces };
    }
    const main = document.querySelector('div[role="main"]') || bodyOf(document);
    const routes = [];
    if (main) {
      const candidates = Array.from(matchesIn(main, '[data-trip-index],div[role="listitem"],div[role="button"]'))
        .filter(el => {
          const txt = clean(textOf(el));
          return txt.length > 8 && txt.length < 1600 && /\b(?:min|mnt|menit|hr|jam|km|m\b|krl|mrt|lrt|transjakarta|bus|walk|jalan)\b/i.test(txt);
        });
      const seenText = new Set();
      for (const el of candidates) {
        if (routes.length >= limit) break;
        const lines = lined(el, 1000).slice(0, 20).map(l => short(l, 180));
        const sig = lines.join(' | ').toLowerCase();
        if (!sig || seenText.has(sig)) continue;
        seenText.add(sig);
        const badges = Array.from(matchesIn(el, 'img[alt],span[aria-label]'))
          .map(node => short(attr(node, 'alt') || attr(node, 'aria-label') || '', 60))
          .filter(Boolean)
          .slice(0, 12);
        routes.push({ lines, badges });
      }
      if (routes.length === 0) {
        const lines = lined(main, 2400).slice(0, 30).map(l => short(l, 180));
        if (lines.length > 0) routes.push({ lines, badges: [] });
      }
    }
    return { mode: 'directions', title: short(titleIn(document), 200), raw_routes: routes };
  };

  // ---- Read-only Webmail OTP Scan (never clicks links or mutates DOM) ----

  const webmailOtpScan = () => {
    const items = [];
    const seen = new Set();
    const pushItem = (sender, subject, snippet, age) => {
      const s = short(sender || '', 80);
      const sub = short(subject || '', 120);
      const body = short(snippet || '', 600);
      const a = short(age || '', 40);
      if (!sub && !body) return;
      const sig = `${s}|${sub}|${body.slice(0, 80)}`.toLowerCase();
      if (seen.has(sig)) return;
      seen.add(sig);
      items.push({ sender: s, subject: sub, snippet: body, age: a });
    };
    const rows = Array.from(matchesIn(document, 'tr[role="row"],div[role="listitem"],div[role="option"],[data-legacy-thread-id]'));
    for (const row of rows) {
      if (items.length >= 25) break;
      if (!rendered(row)) continue;
      const lines = lined(row, 400);
      if (lines.length === 0) continue;
      const sender = lines[0] || '';
      const subject = lines[1] || lines[0] || '';
      const age = lines.length > 2 ? lines[lines.length - 1] : '';
      const snippet = lines.join(' ');
      pushItem(sender, subject, snippet, age);
    }
    // Also read currently open email pane (read-only) if visible
    const main = document.querySelector('div[role="main"]') || bodyOf(document);
    if (main) {
      const h = main.querySelector('h2,h1');
      const subject = h ? clean(textOf(h)) : short(titleIn(document), 120);
      const bodyText = lined(main, 3000).slice(0, 30).join(' ');
      if (bodyText) {
        pushItem('', subject, bodyText, 'open');
      }
    }
    return { title: short(titleIn(document), 200), items };
  };

  const tools = { snapshot, mark, rest, changes, control, played, pair, carry, fileField, fileHeld, filesNow, text, links, state, present, frame, aim, still, beside, gesture, openField, took, put, submit, select, scroll, mapsExtract, webmailOtpScan };
  return Object.fromEntries(Object.entries(tools).map(([key, tool]) => [key, args => answer(() => tool(args))]));
}
