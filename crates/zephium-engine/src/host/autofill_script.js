(function () {
  "use strict";
  const KEY = "__ZEPHIUM_AF_KEY__";
  if (Object.prototype.hasOwnProperty.call(globalThis, KEY)) return;

  /*__ZEPHIUM_FIELD_TOOLS__*/
  const defineProperty = Object.defineProperty;
  const stringify = JSON.stringify;
  const addListener = EventTarget.prototype.addEventListener;
  const docQsa = Document.prototype.querySelectorAll;
  const frameSrcGet = getOwnProp(HTMLIFrameElement.prototype, "src").get;
  const NativeMutationObserver = globalThis.MutationObserver;
  const observeChanges = NativeMutationObserver && NativeMutationObserver.prototype.observe;
  const stopObserving = NativeMutationObserver && NativeMutationObserver.prototype.disconnect;
  const pushStateOrig = History.prototype.pushState;
  const replaceStateOrig = History.prototype.replaceState;

  const MAX_QUEUE = 16;
  const queue = [];
  const idMap = new WeakMap();
  // Weak, so a form the page removed is not kept alive for as long as the page
  // lives: apps replace their forms for hours without another document.
  const byId = new Map();
  const NativeWeakRef = globalThis.WeakRef;
  const derefWeak = NativeWeakRef.prototype.deref;
  let nextId = 1;
  let lastFocusedId = null;
  let suppressFocusId = null;
  let suppressFocusUntil = 0;
  let trackedPasswordEl = null;
  let trackedUsernameEl = null;
  let trackedCardForm = null;
  // Watches the page's changes, and only while a password that was typed has
  // not been told of: an app may take its field away without a word.
  const observer = NativeMutationObserver
    ? new NativeMutationObserver(() => {
        if (trackedPasswordEl && !trackedPasswordEl.isConnected) {
          captureTrackedPending();
          track(null, null);
        }
      })
    : null;
  let watched = false;
  // The frame the person went into, whose fields only native can look at.
  let lastFrame = null;
  // The login last told of, whole: a changed password may be as long as the old.
  let lastLogin = null;
  // Fields that were a password once. A page that shows one turns it into a
  // text field, which is a password all the same.
  const secret = new WeakSet();

  // What a login asks for beside the password, in the words sites use.
  const IDENTIFIER_RE =
    /(e-?mail|user|login|log[-_\s]?in|phone|\btel\b|mobile|ponsel|\bhp\b|no[-_\s]?hp|nomor|account|akun|identifier|\bnip\b|member[-_\s]?id)/i;
  // Codes, puzzles and searches, which are no part of a login that is kept.
  const NOT_LOGIN_RE =
    /(one[-_\s]?time|\botp\b|2fa|mfa|totp|verif|kode|captcha|pass[-_\s]?code|security[-_\s]?code|\bcode\b|\bpin\b|search|query|cari\b|coupon|voucher|promo)/i;
  // Buttons that do something other than send the form they stand in.
  const NOT_SUBMIT_RE =
    /(show|hide|reveal|toggle|forgot|reset|lihat|tampil|sembunyi|lupa|close|cancel|batal|tutup|back|kembali)/i;
  const SUBMIT_RE =
    /(pay|bayar|check[-_\s]?out|order|pesan|purchase|buy|beli|subscribe|langgan|start|confirm|konfirmasi|add|tambah|log[-_\s]?in|sign[-_\s]?in|sign[-_\s]?up|log[-_\s]?on|next|continue|submit|register|create|save|change|update|masuk|lanjut|berikut|daftar|kirim|simpan|ubah)/i;
  const SENSITIVE_FORM_RE =
    /(password|passwd|pwd|passcode|cc-|cc_|cardnumber|card[-_]?number|cardno|cvv|cvc|csc|cid|security[-_]?code|otp|2fa|mfa|totp|one[-_]?time|pin|captcha|csrf|xsrf|token|nonce|secret|ssn|nik|ktp|npwp|iban|search|query)/i;

  function enqueue(evt) {
    if (queue.length >= MAX_QUEUE) queue.shift();
    queue.push(evt);
  }

  function ensureId(el) {
    let id = idMap.get(el);
    if (!id) {
      id = `f${nextId++}`;
      idMap.set(el, id);
      for (const [known, ref] of byId) {
        const field = apply(derefWeak, ref, []);
        if (!field || !field.isConnected) byId.delete(known);
      }
    }
    // A field taken off the page and put back keeps its id.
    if (!byId.has(id)) byId.set(id, new NativeWeakRef(el));
    return id;
  }

  function fieldById(id) {
    const ref = byId.get(id);
    return ref ? apply(derefWeak, ref, []) : undefined;
  }

  function isTextual(el) {
    if (!(el instanceof HTMLInputElement) || secret.has(el)) return false;
    return el.type === "email" || el.type === "text" || el.type === "tel";
  }

  function isPassword(el) {
    if (!(el instanceof HTMLInputElement)) return false;
    if (el.type === "password") {
      // A code is often asked for in a password field.
      const h = fieldHint(el);
      if (h.ac.includes("one-time-code") || isCvvField(el)) return false;
      if (h.ac === "" && NOT_LOGIN_RE.test(`${h.name} ${h.id}`) && !/pass|pwd|sandi/i.test(h.combined)) return false;
      secret.add(el);
      return true;
    }
    return secret.has(el);
  }

  function canIdentify(el) {
    if (!isTextual(el) || isCvvField(el)) return false;
    const h = fieldHint(el);
    if (h.ac.includes("cc-") || h.ac.includes("one-time-code")) return false;
    return !NOT_LOGIN_RE.test(`${h.name} ${h.id}`) || IDENTIFIER_RE.test(`${h.name} ${h.id}`);
  }

  // A field that asks who is signing in, by what it is called.
  function isIdentifier(el) {
    if (!canIdentify(el)) return false;
    const h = fieldHint(el);
    if (h.ac.includes("username") || h.ac.includes("webauthn")) return true;
    if (NOT_LOGIN_RE.test(h.combined) || el.getAttribute("role") === "searchbox") return false;
    return el.type === "email" || h.ac.includes("email") || IDENTIFIER_RE.test(h.combined);
  }

  // What belongs together with a field. Without a form, an app may wrap every
  // field in boxes of its own: it is the nearest box that also holds the
  // field's counterpart, or else the nearest one there is.
  function containerOf(el) {
    if (el.form) return el.form;
    const wants = isPassword(el) ? isIdentifier : isPassword;
    let steps = 0;
    if (ofCard(cardRole(el))) {
      for (let box = el.parentElement; box && steps < 16; box = box.parentElement, steps += 1) {
        const roles = inputsIn(box).filter(isVisibleInput).map(cardRole);
        const dated = roles.includes("cc-exp") || roles.includes("cc-exp-year");
        if (roles.includes("cc-number") && dated) return box;
        if (box === document.body) break;
      }
      steps = 0;
    }
    for (let box = el.parentElement; box && steps < 12; box = box.parentElement, steps += 1) {
      if (inputsIn(box).some((c) => c !== el && isVisibleInput(c) && wants(c))) return box;
      if (box === document.body || box.tagName === "FORM") break;
    }
    return el.closest('[role="dialog"], main, section, article, div') || document.body;
  }

  // The box a button sends, where no form says: the nearest with something in it.
  function sentBy(button) {
    if (button.form) return button.form;
    const form = button.closest("form");
    if (form) return form;
    let steps = 0;
    for (let box = button.parentElement; box && steps < 12; box = box.parentElement, steps += 1) {
      if (inputsIn(box).some((c) => c instanceof HTMLInputElement && isVisibleInput(c) && valOf(c) !== "")) return box;
      if (box === document.body) break;
    }
    return containerOf(button);
  }

  function findPasswordPeer(el) {
    return inputsIn(containerOf(el)).find((cand) => isVisibleInput(cand) && isPassword(cand)) || null;
  }

  function findUsernamePeer(passwordEl) {
    const all = inputsIn(containerOf(passwordEl));
    const before = all.slice(0, Math.max(0, all.indexOf(passwordEl))).reverse();
    const shown = before.filter((cand) => isVisibleInput(cand) && canIdentify(cand));
    return shown.find(isIdentifier) || shown[0] || null;
  }

  // The name a password step carries along without showing it. It is only read,
  // never filled.
  function carriedName(root) {
    const found = inputsIn(root).find((c) => {
      if (!(c instanceof HTMLInputElement) || c.type === "password" || secret.has(c) || valOf(c) === "") return false;
      return fieldHint(c).ac.includes("username") || (isTextual(c) && !isVisibleInput(c) && isIdentifier(c));
    });
    return found ? valOf(found).trim() : "";
  }

  // Which of a form's passwords is the one to keep: a new one where there is
  // one, as when an account is made or a password changed.
  function passwordToKeep(controls) {
    const filled = controls.filter((c) => isPassword(c) && valOf(c) !== "");
    if (filled.length < 2) return filled[0] || null;
    const marked = filled.find((c) => fieldHint(c).ac.includes("new-password"));
    if (marked) return marked;
    // One value given twice is new and its confirmation; of two that differ
    // the first is the old one.
    const twice = filled.find((c, at) => filled.some((d, other) => other > at && valOf(d) === valOf(c)));
    return twice || filled[1];
  }

  function tellLogin(username, password) {
    if (password === "" || password.length > 4096) return;
    if (lastLogin && lastLogin.username === username && lastLogin.password === password) return;
    lastLogin = { username, password };
    enqueue({ kind: "login_submit", username, password });
  }

  function watch(on) {
    if (!observer || watched === on) return;
    watched = on;
    if (on) apply(observeChanges, observer, [document, { childList: true, subtree: true }]);
    else apply(stopObserving, observer, []);
  }

  /** The password being typed, and the name it is for. */
  function track(password, username) {
    trackedPasswordEl = password;
    trackedUsernameEl = username;
    watch(password !== null);
  }

  function classifyInput(el) {
    if (!(el instanceof HTMLInputElement) || !isVisibleInput(el)) return null;
    const type = (el.type || "text").toLowerCase();
    const h = fieldHint(el);
    if (cardRole(el) === "cc-csc") {
      trackedCardForm = containerOf(el);
      return { category: "payment", fieldKey: "cc-csc" };
    }
    if (isPassword(el)) {
      track(el, findUsernamePeer(el));
      return { category: "password", fieldKey: "password" };
    }
    if (type === "password") return null;
    const role = cardRole(el);
    if (ofCard(role)) {
      trackedCardForm = containerOf(el);
      return { category: "payment", fieldKey: role };
    }
    if (type === "email" || type === "text" || type === "tel") {
      const pw = canIdentify(el) ? findPasswordPeer(el) : null;
      if (pw) {
        track(pw, el);
        return { category: "password", fieldKey: "username" };
      }
      // A login that asks for the password on its next step. Where no account
      // is saved, the field is offered what any form is.
      if (isIdentifier(el)) return { category: "password", fieldKey: "username", formKey: formKeyOf(el, h, type) || "" };
    }
    const key = formKeyOf(el, h, type);
    return key ? { category: "form", fieldKey: key } : null;
  }

  function formKeyOf(el, h, type) {
    if (type !== "text" && type !== "email" && type !== "tel" && type !== "url") return null;
    if (secret.has(el)) return null;
    if (h.ac === "off" || h.ac === "false" || h.ac.includes("one-time-code")) return null;
    const rawKey = h.ac || h.name || h.id;
    if (!rawKey || rawKey === "q" || rawKey === "s" || SENSITIVE_FORM_RE.test(rawKey)) return null;
    return rawKey.slice(0, 64);
  }

  function emitFocus(el) {
    lastFrame = null;
    const info = classifyInput(el);
    if (!info) {
      if (lastFocusedId !== null) {
        lastFocusedId = null;
        enqueue({ kind: "blur" });
      }
      return;
    }
    const id = ensureId(el);
    lastFocusedId = id;
    const prefix = info.category === "payment" || info.fieldKey === "password" ? "" : valOf(el).slice(0, 64);
    enqueue({
      kind: "focus",
      fieldId: id,
      category: info.category,
      fieldKey: info.fieldKey,
      formKey: info.formKey || "",
      rect: rectOf(el),
      query: prefix,
    });
  }

  // The addresses of the frames the person can see: large enough to use, and
  // under nothing. One that stands on the page hidden as well is left out, for
  // native could not tell the two apart.
  function shownFrames() {
    const shown = new Set();
    const hidden = new Set();
    for (const frame of apply(docQsa, document, ["iframe"])) {
      const rect = apply(getRect, frame, []);
      const usable = isShown(frame) && rect.width >= 30 && rect.height >= 10 && !isCovered(frame);
      (usable ? shown : hidden).add(apply(frameSrcGet, frame, []));
    }
    return [...shown].filter((src) => src !== "" && !hidden.has(src));
  }

  let lastCard = "";
  function tellCard(kind, card) {
    const whole = stringify(card);
    if (kind === "card_submit" && whole === lastCard) return;
    lastCard = whole;
    enqueue({ kind, ...card });
  }

  function captureContainer(root) {
    if (!root) return;
    const controls = inputsIn(root);
    // 1. Login candidate, or the first step of one
    const pwEl = passwordToKeep(controls);
    if (pwEl) {
      const first = controls.find((c) => isPassword(c) && isVisibleInput(c)) || pwEl;
      const userEl = findUsernamePeer(first) || (trackedPasswordEl === pwEl ? trackedUsernameEl : null);
      const username = (userEl && valOf(userEl).trim()) || carriedName(root);
      tellLogin(username, valOf(pwEl));
      // Typed again, it is tracked again.
      if (pwEl === trackedPasswordEl) watch(false);
    } else {
      const named = controls.filter((c) => isVisibleInput(c) && isIdentifier(c) && valOf(c).trim() !== "");
      const name = named.length === 1 ? valOf(named[0]).trim() : "";
      if (name !== "" && name.length <= 256) enqueue({ kind: "login_identifier", username: name });
    }

    // 2. A card. One whose fields stand in the frames of the company that takes
    // the payment leaves here only its owner and where they are billed.
    const card = readCard(controls);
    if (card.pan !== "" && card.month > 0 && card.year > 0) {
      tellCard("card_submit", card);
    } else {
      const frames = shownFrames();
      if (frames.length > 0) tellCard("frames_sent", { ...card, frames: frames.slice(0, 32) });
    }

    // 3. General reusable form answers (strictly excluding sensitive fields)
    const entries = [];
    for (const c of controls) {
      if (!(c instanceof HTMLInputElement) || !isVisibleInput(c)) continue;
      if (isCvvField(c) || c.type === "password" || secret.has(c)) continue;
      if (ofCard(cardRole(c))) continue;
      const type = (c.type || "text").toLowerCase();
      if (type !== "text" && type !== "email" && type !== "tel" && type !== "url") continue;
      const h = fieldHint(c);
      if (h.ac === "off" || h.ac === "false" || h.ac.includes("one-time-code")) continue;
      const key = (h.ac || h.name || h.id).slice(0, 64);
      const v = valOf(c).trim();
      if (!key || !v || v.length > 256 || SENSITIVE_FORM_RE.test(key) || luhnValid(v)) continue;
      entries.push({ fieldKey: key, value: v, inputType: type, autocomplete: h.ac });
      if (entries.length >= 16) break;
    }
    if (entries.length > 0) {
      enqueue({ kind: "form_submit", entries });
    }
  }

  // Whether pressing a button sends what stands beside it: by its type where
  // that says so, else by its words. One that shows a password does not.
  function sends(button) {
    const type = (button.getAttribute("type") || "").toLowerCase();
    if (type === "reset") return false;
    if (type === "submit") return true;
    const words = `${button.getAttribute("aria-label") || ""} ${button.id} ${(button.textContent || "").slice(0, 80)}`;
    if (SUBMIT_RE.test(words)) return true;
    if (type === "button" || button.tagName !== "BUTTON") return false;
    return !NOT_SUBMIT_RE.test(words);
  }

  function captureTrackedPending() {
    if (trackedPasswordEl && valOf(trackedPasswordEl).length > 0) {
      const username = trackedUsernameEl ? valOf(trackedUsernameEl).trim() : "";
      tellLogin(username, valOf(trackedPasswordEl));
      watch(false);
    }
    if (trackedCardForm) {
      captureContainer(trackedCardForm);
    }
  }

  apply(addListener, document, [
    "focusin",
    (e) => {
      if (filling || !(e.target instanceof HTMLInputElement)) return;
      if (suppressFocusId !== null) {
        const skip = idMap.get(e.target) === suppressFocusId && Date.now() < suppressFocusUntil;
        suppressFocusId = null;
        if (skip) return;
      }
      emitFocus(e.target);
    },
    true,
  ]);

  // Going into a frame, the window loses the focus and the frame's element is
  // the active one. Which frames matter is for native to say.
  apply(addListener, window, [
    "blur",
    () => {
      setTimeout(() => {
        const frame = document.activeElement;
        if (!(frame instanceof HTMLIFrameElement) || frame === lastFrame || !isShown(frame)) return;
        lastFrame = frame;
        lastFocusedId = "frame";
        enqueue({ kind: "frame_focus", rect: rectOf(frame), frames: [apply(frameSrcGet, frame, [])] });
      });
    },
    false,
  ]);

  apply(addListener, document, [
    "input",
    (e) => {
      if (!filling && e.target instanceof HTMLInputElement && document.activeElement === e.target) {
        // Only typing narrows the list. A page that sets a value and says so
        // itself could move other rows under the pointer; the field is still
        // looked at, for a password it now holds.
        if (e.isTrusted) emitFocus(e.target);
        else classifyInput(e.target);
      }
    },
    true,
  ]);

  apply(addListener, document, [
    "focusout",
    () => {
      if (!filling && lastFocusedId !== null) {
        lastFocusedId = null;
        enqueue({ kind: "blur" });
      }
    },
    true,
  ]);

  apply(addListener, document, [
    "submit",
    (e) => {
      if (e.target instanceof HTMLElement) captureContainer(e.target);
    },
    true,
  ]);

  apply(addListener, document, [
    "click",
    (e) => {
      const target =
        e.target instanceof Element ? e.target.closest('button, input[type="submit"], [role="button"]') : null;
      if (!target || !sends(target)) return;
      const root = sentBy(target);
      captureContainer(root);
      // A pay button often stands apart from the card it pays with.
      const card = trackedCardForm;
      if (card && card.isConnected && !root.contains(card)) captureContainer(card);
    },
    true,
  ]);

  apply(addListener, document, [
    "keydown",
    (e) => {
      if (e.key === "Enter" && e.target instanceof HTMLInputElement) {
        captureContainer(containerOf(e.target));
      }
    },
    true,
  ]);

  apply(addListener, window, [
    "scroll",
    () => {
      if (lastFocusedId !== null) enqueue({ kind: "blur" });
    },
    true,
  ]);

  apply(addListener, window, [
    "resize",
    () => {
      if (lastFocusedId !== null) enqueue({ kind: "blur" });
    },
    false,
  ]);

  apply(addListener, window, [
    "pagehide",
    () => {
      captureTrackedPending();
      watch(false);
    },
    true,
  ]);

  if (pushStateOrig) {
    History.prototype.pushState = function (...args) {
      captureTrackedPending();
      return apply(pushStateOrig, this, args);
    };
  }
  if (replaceStateOrig) {
    History.prototype.replaceState = function (...args) {
      captureTrackedPending();
      return apply(replaceStateOrig, this, args);
    };
  }

  function fill(payload) {
    if (!payload || typeof payload !== "object") return "rejected_field";
    if (payload.kind === "payment" && payload.beside) {
      // The card's own fields are in a frame: only its owner and where they
      // are billed belong here, in the form that frame is part of.
      const field = payload.fieldId ? fieldById(payload.fieldId) : null;
      const from = field || (lastFrame && lastFrame.isConnected ? lastFrame : null);
      const root = from ? from.closest("form") || from.closest('[role="dialog"], main, section') : null;
      return root && fillCard(inputsIn(root), payload, true) ? "filled" : "rejected_field";
    }
    // A named field must still be the one the user saw; never guess another
    // unless an explicit consent-gated MCP blind-fill requested auto-discovery.
    let target = payload.fieldId ? fieldById(payload.fieldId) : document.activeElement;
    if (
      payload.kind === "payment" &&
      payload.autoDiscover === true &&
      (!(target instanceof HTMLInputElement) || !isVisibleInput(target) || !ofCard(cardRole(target)))
    ) {
      target = inputsIn(document).find((el) => isVisibleInput(el) && ofCard(cardRole(el))) || null;
    }
    if (!(target instanceof HTMLInputElement) || !isVisibleInput(target)) return "stale_target";
    const result = fillTarget(target, payload);
    if (result === "filled") {
      suppressFocusId = idMap.get(target) || null;
      suppressFocusUntil = Date.now() + 500;
      try {
        if (document.activeElement !== target) target.focus({ preventScroll: true });
      } catch (_) {}
    }
    return result;
  }

  function fillTarget(target, payload) {
    if (payload.kind === "password") {
      const root = containerOf(target);
      const pwEl =
        isPassword(target)
          ? target
          : findPasswordPeer(target) || inputsIn(root).find((c) => isVisibleInput(c) && isPassword(c));
      const userEl =
        isPassword(target) ? findUsernamePeer(target) : canIdentify(target) ? target : null;
      let ok = false;
      if (userEl && isVisibleInput(userEl) && typeof payload.username === "string") {
        ok = setVal(userEl, payload.username) || ok;
      }
      if (pwEl && isVisibleInput(pwEl) && typeof payload.password === "string") {
        ok = setVal(pwEl, payload.password) || ok;
      }
      return ok ? "filled" : "rejected_field";
    }

    if (payload.kind === "payment") {
      const root = containerOf(target);
      if (fillCard(inputsIn(root), payload, false)) return "filled";
      return "rejected_field";
    }

    if (payload.kind === "form" && typeof payload.value === "string") {
      if (isCvvField(target) || target.type === "password" || secret.has(target)) return "rejected_field";
      return setVal(target, payload.value) ? "filled" : "rejected_field";
    }

    return "rejected_field";
  }

  function drain() {
    if (queue.length === 0) return "[]";
    const batch = queue.splice(0, queue.length);
    return stringify(batch);
  }

  defineProperty(globalThis, KEY, {
    value: Object.freeze({ drain, fill, frames: () => stringify(shownFrames()) }),
    writable: false,
    configurable: false,
    enumerable: false,
  });
})();
