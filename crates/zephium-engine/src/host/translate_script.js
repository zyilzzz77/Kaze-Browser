// Reads and writes the text of a page for translation. It runs in a world of
// its own, so the page can neither see its state nor call it, and only when
// asked: nothing stays behind that watches the page.
(op, arg) => {
  "use strict";
  const SKIP = new Set([
    "script", "style", "noscript", "template", "code", "pre", "kbd", "samp", "var", "textarea",
    "input", "select", "option", "iframe", "object", "embed", "svg", "math", "canvas", "audio",
    "video",
  ]);
  const MOST = 20000;
  const LONGEST = 8000;
  const root = document.documentElement;
  const optedOut = (el) =>
    el.getAttribute("translate") === "no" || el.classList.contains("notranslate");
  // The page's own opt-out on <html> or <body> holds back the offer, not a
  // person who asks.
  const skipped = (el) =>
    SKIP.has(el.localName) ||
    el.isContentEditable ||
    (el !== root && el !== document.body && optedOut(el));
  const walker = (from) =>
    document.createTreeWalker(from, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (n) => {
      if (n.nodeType === 1) return skipped(n) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
      return /\p{L}/u.test(n.data) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
    });
  const shown = (el) => el.checkVisibility({ visibilityProperty: true });

  if (op === "probe") {
    const said = document.querySelector('meta[http-equiv="content-language" i]');
    const meta = document.querySelector('meta[name="google" i]');
    let text = "";
    const seen = new Set();
    const read = (from) => {
      const walk = walker(from);
      for (let n, steps = 0; text.length < 1200 && steps < MOST && (n = walk.nextNode()); steps++) {
        if (n.nodeType === 1 || seen.has(n) || !n.parentElement || !shown(n.parentElement)) continue;
        seen.add(n);
        text += `${n.data.trim().slice(0, 400)} `;
      }
    };
    // What the page is about, before its menus.
    for (const from of document.querySelectorAll("main, [role=main], article")) read(from);
    if (document.body) read(document.body);
    return {
      lang: (root.lang || said?.content || "").slice(0, 64),
      optedOut:
        optedOut(root) ||
        (!!document.body && optedOut(document.body)) ||
        /\bnotranslate\b/i.test(meta?.content ?? meta?.getAttribute("value") ?? ""),
      text: text.slice(0, 1200),
    };
  }

  const S = (globalThis.zephiumTranslate ??= {
    next: 1,
    /** What was read and not written yet: id -> [node, text]. */
    sent: new Map(),
    /** What each written node held and holds. */
    kept: new WeakMap(),
    refs: [],
    /** Elements given a direction of their own for the translation. */
    dirs: [],
    queue: [],
  });

  function scan() {
    const boxes = new Map();
    const found = [];
    const roots = [document.body];
    const tall = innerHeight;
    const box = (el) => {
      let at = boxes.get(el);
      if (at === undefined) {
        at = shown(el) ? el.getBoundingClientRect() : null;
        boxes.set(el, at);
      }
      return at;
    };
    while (roots.length && found.length < MOST) {
      const from = roots.pop();
      if (!from) continue;
      const walk = walker(from);
      for (let n; found.length < MOST && (n = walk.nextNode()); ) {
        if (n.nodeType === 1) {
          if (n.shadowRoot) roots.push(n.shadowRoot);
          continue;
        }
        if (S.kept.get(n)?.translated === n.data) continue;
        // Text directly in a shadow root stands where its host does.
        const holder = n.parentElement ?? from.host;
        const at = holder && box(holder);
        if (!at) continue;
        // In view first, then what lies below, then above.
        const far = at.bottom < 0 ? tall - at.bottom : at.top > tall ? at.top : 0;
        found.push([far, found.length, new WeakRef(n)]);
      }
    }
    S.queue = found.sort((a, b) => a[0] - b[0] || a[1] - b[1]).map((f) => f[2]);
  }

  if (op === "collect") {
    if (arg.restart) {
      S.sent.clear();
      scan();
    }
    const items = [];
    let chars = 0;
    let at = 0;
    for (; at < S.queue.length && items.length < arg.items; at++) {
      const n = S.queue[at].deref();
      if (!n?.isConnected || !n.data || n.data.length > LONGEST) continue;
      if (items.length && chars + n.data.length > arg.chars) break;
      const id = S.next++;
      S.sent.set(id, [new WeakRef(n), n.data]);
      items.push([id, n.data]);
      chars += n.data.length;
    }
    S.queue.splice(0, at);
    return { items, more: S.queue.length > 0 };
  }

  if (op === "apply") {
    const ready = [];
    for (const [id, text] of arg.items) {
      const [ref, original] = S.sent.get(id) ?? [];
      S.sent.delete(id);
      const n = ref?.deref();
      // Whatever the page has changed since is the page's.
      if (n?.isConnected && n.data === original) ready.push([n, original, text]);
    }
    // Every style is read before the first write.
    const way = arg.rtl ? "rtl" : "ltr";
    const turned = new Set();
    for (const [n] of ready) {
      const el = n.parentElement;
      if (el && !turned.has(el) && !el.hasAttribute("dir") && getComputedStyle(el).direction !== way)
        turned.add(el);
    }
    for (const [n, original, text] of ready) {
      if (!S.kept.has(n)) S.refs.push(new WeakRef(n));
      S.kept.set(n, { original, translated: text });
      if (text !== original) n.data = text;
    }
    for (const el of turned) {
      el.setAttribute("dir", "auto");
      S.dirs.push(new WeakRef(el));
    }
    return ready.length;
  }

  if (op === "show") {
    S.refs = S.refs.filter((ref) => {
      const n = ref.deref();
      const kept = n && S.kept.get(n);
      if (!kept) return false;
      const [from, to] = arg.translated
        ? [kept.original, kept.translated]
        : [kept.translated, kept.original];
      if (n.data === from && from !== to) n.data = to;
      return true;
    });
    S.dirs = S.dirs.filter((ref) => {
      const el = ref.deref();
      if (!el) return false;
      if (arg.translated && !el.hasAttribute("dir")) el.setAttribute("dir", "auto");
      if (!arg.translated && el.getAttribute("dir") === "auto") el.removeAttribute("dir");
      return true;
    });
    return true;
  }
  return null;
}
