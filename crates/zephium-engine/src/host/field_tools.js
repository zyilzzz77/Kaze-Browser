  // Shared by the script of a page and the one of a payment frame, and set
  // into both as it stands: what a field is, how one is read and filled.
  const apply = Reflect.apply;
  const getOwnProp = Object.getOwnPropertyDescriptor;
  const inputValDesc = getOwnProp(HTMLInputElement.prototype, "value");
  const inputValGet = inputValDesc && inputValDesc.get;
  const inputValSet = inputValDesc && inputValDesc.set;
  const selectValDesc = getOwnProp(HTMLSelectElement.prototype, "value");
  const selectValGet = selectValDesc && selectValDesc.get;
  const selectValSet = selectValDesc && selectValDesc.set;
  const getRect = Element.prototype.getBoundingClientRect;
  const checkVisible = Element.prototype.checkVisibility;
  const elQsa = Element.prototype.querySelectorAll;
  const pointed = Document.prototype.elementFromPoint;
  const intoView = Element.prototype.scrollIntoView;
  const dispatchEvt = EventTarget.prototype.dispatchEvent;
  const NativeEvent = globalThis.Event;
  const NativeInputEvent = globalThis.InputEvent;
  const NativeFocusEvent = globalThis.FocusEvent;
  const getComputed = globalThis.getComputedStyle;

  // True while a host-driven fill dispatches events, so the page's own input
  // handlers cannot re-open the suggestion list over the value just written.
  let filling = false;

  function valOf(el) {
    try {
      if (el instanceof HTMLInputElement && inputValGet) return String(apply(inputValGet, el, []));
      if (el instanceof HTMLSelectElement && selectValGet) return String(apply(selectValGet, el, []));
    } catch (_) {}
    return "";
  }

  function setVal(el, value) {
    const text = String(value);
    filling = true;
    try {
      focusEvents(el, "focus", "focusin");
      if (el instanceof HTMLInputElement && inputValSet) {
        apply(inputValSet, el, [text]);
      } else if (el instanceof HTMLSelectElement && selectValSet) {
        apply(selectValSet, el, [text]);
      } else {
        return false;
      }
      let inputEvent;
      try {
        inputEvent = NativeInputEvent
          ? new NativeInputEvent("input", {
              bubbles: true,
              composed: true,
              inputType: "insertReplacementText",
              data: text,
            })
          : new NativeEvent("input", { bubbles: true, composed: true });
      } catch (_) {
        inputEvent = new NativeEvent("input", { bubbles: true, composed: true });
      }
      apply(dispatchEvt, el, [inputEvent]);
      apply(dispatchEvt, el, [new NativeEvent("change", { bubbles: true })]);
      focusEvents(el, "blur", "focusout");
      return true;
    } catch (_) {
      return false;
    } finally {
      filling = false;
    }
  }

  // Frameworks check a field as it is left, and some take its value only then.
  // The real focus stays where it is, on the field the person chose.
  function focusEvents(el, own, bubbling) {
    apply(dispatchEvt, el, [new NativeFocusEvent(own, { composed: true })]);
    apply(dispatchEvt, el, [new NativeFocusEvent(bubbling, { bubbles: true, composed: true })]);
  }

  // Shown to the person, and where they can get to: a page would collect in
  // any other field what they cannot see being filled.
  function isShown(el) {
    if (!el.isConnected) return false;
    try {
      const style = getComputed(el);
      if (!style || style.display === "none" || style.visibility === "hidden") return false;
      if (Number.parseFloat(style.opacity || "1") <= 0.01) return false;
      const rect = apply(getRect, el, []);
      if (!rect || rect.width < 2 || rect.height < 2) return false;
      if (checkVisible && !apply(checkVisible, el, [{ opacityProperty: true, visibilityProperty: true }])) return false;
      return rect.right + globalThis.scrollX > 0 && rect.bottom + globalThis.scrollY > 0;
    } catch (_) {
      return false;
    }
  }

  function middleOf(el) {
    const r = apply(getRect, el, []);
    const [x, y] = [r.left + r.width / 2, r.top + r.height / 2];
    return x < 0 || y < 0 || x >= globalThis.innerWidth || y >= globalThis.innerHeight ? null : [x, y];
  }

  // Whether something else lies over the middle of it. Out of view, that is
  // not known: it is then taken as reachable.
  function isCovered(el) {
    const middle = middleOf(el);
    return middle !== null && apply(pointed, document, middle) !== el;
  }

  // Whether the person can really see a field about to take a card's number
  // or code. One further down is brought into view first; one that cannot be,
  // or that anything but its own label lies over, takes neither.
  function isInSight(el) {
    if (middleOf(el) === null) apply(intoView, el, [{ block: "nearest", inline: "nearest", behavior: "instant" }]);
    const middle = middleOf(el);
    if (middle === null) return false;
    const over = apply(pointed, document, middle);
    return over === el || Array.from(el.labels || []).some((label) => over !== null && label.contains(over));
  }

  function isVisibleInput(el) {
    if (!(el instanceof HTMLInputElement || el instanceof HTMLSelectElement)) return false;
    if (el.disabled) return false;
    if (el instanceof HTMLInputElement && (el.readOnly || el.type === "hidden")) return false;
    return isShown(el);
  }

  function fieldHint(el) {
    const ac = (el.getAttribute("autocomplete") || "").trim().toLowerCase();
    const name = (el.getAttribute("name") || "").trim().toLowerCase();
    const id = (el.getAttribute("id") || "").trim().toLowerCase();
    const ph = (el.getAttribute("placeholder") || "").trim().toLowerCase();
    const aria = (el.getAttribute("aria-label") || "").trim().toLowerCase();
    return { ac, name, id, ph, aria, combined: `${ac} ${name} ${id} ${ph} ${aria}` };
  }

  function inputsIn(root) {
    if (!root) return [];
    try {
      return Array.from(apply(elQsa, root, ["input, select"]));
    } catch (_) {
      return [];
    }
  }

  function rectOf(el) {
    const r = apply(getRect, el, []);
    return { x: r.left, y: r.top, width: r.width, height: r.height };
  }

  // ---- Payment cards ----

  const CVV_RE =
    /(cvv2?|cvc2?|(^|[^a-z])(cvn|csc|cid)|security[-_\s]?code|card[-_\s]?code|verification[-_\s]?value|kode[-_\s]?keamanan)(?![a-z])/i;
  const CARD_NUMBER_RE =
    /(card[-_\s]?(num|no(?![a-z]))|cc[-_\s]?(num|no(?![a-z]))|(^|[^a-z])pan(?![a-z])|(nomor|no\.?)[-_\s]?kartu)/i;
  const CARD_NAME_RE =
    /(card[-_\s]?holder|name[-_\s]?on[-_\s]?(the[-_\s]?)?card|cc[-_\s]?name|card[-_\s]?name|nama[-_\s]?(di|pada|pemilik)[-_\s]?kartu|pemilik[-_\s]?kartu)/i;
  const EXPIRY_RE =
    /(expir|cc[-_\s]?exp|card[-_\s]?exp|exp[-_\s]?date|(^|[^a-z])exp(?![a-z])|masa[-_\s]?berlaku|berlaku[-_\s]?(hingga|sampai)|valid[-_\s]?(thru|until)|kedaluwarsa)/i;
  const BOTH_RE = /m{1,2}\s*[/\-.]?\s*(y{2,4}|t{2,4}|a{2,4}|j{2,4})(?![a-z])/i;
  const MONTH_RE = /((exp|card|cc)[-_\s\w]*(month|bulan|mm(?![a-z]))|(month|bulan)[-_\s]?exp)/i;
  const YEAR_RE = /((exp|card|cc)[-_\s\w]*(year|tahun|yy(yy)?(?![a-z]))|(year|tahun)[-_\s]?exp)/i;
  const POSTAL_RE = /((^|[^a-z])zip(?![a-z]{3})|zip[-_\s]?code|postal|post[-_\s]?code|kode[-_\s]?pos)/i;
  const COUNTRY_RE = /(country|negara)/i;

  function cardHint(el) {
    const h = fieldHint(el);
    let label = "";
    try {
      label = Array.from(el.labels || [], (one) => one.textContent || "").join(" ").slice(0, 80);
    } catch (_) {}
    const stable = el.getAttribute("data-elements-stable-field-name") || "";
    return { ...h, combined: `${h.combined} ${stable} ${label.toLowerCase()}` };
  }

  function isCvvField(el) {
    return CVV_RE.test(cardHint(el).combined);
  }

  // What a field holds of a card. The place a card is billed to counts only
  // beside the card itself, which the caller sees to.
  function cardRole(el) {
    if (!(el instanceof HTMLInputElement || el instanceof HTMLSelectElement)) return null;
    if (el instanceof HTMLInputElement && !["text", "tel", "number", "password", ""].includes(el.type)) return null;
    const h = cardHint(el);
    const token = h.ac.split(/\s+/).find((word) => word.startsWith("cc-"));
    if (token === "cc-csc" || CVV_RE.test(h.combined)) return "cc-csc";
    if (el instanceof HTMLInputElement && el.type === "password") return null;
    const known = ["cc-number", "cc-name", "cc-exp", "cc-exp-month", "cc-exp-year"];
    if (known.includes(token)) return token;
    if (h.ac.includes("postal-code")) return "postal";
    if (/(^|\s)country/.test(h.ac)) return "country";
    if (/^mm?$/.test(h.ph)) return "cc-exp-month";
    if (/^(yy|yyyy|tt|tttt|aa|aaaa)$/.test(h.ph)) return "cc-exp-year";
    if (CARD_NUMBER_RE.test(h.combined)) return "cc-number";
    if (CARD_NAME_RE.test(h.combined)) return "cc-name";
    if (BOTH_RE.test(h.combined) && el instanceof HTMLInputElement) return "cc-exp";
    if (MONTH_RE.test(h.combined)) return "cc-exp-month";
    if (YEAR_RE.test(h.combined)) return "cc-exp-year";
    if (EXPIRY_RE.test(h.combined)) return el instanceof HTMLInputElement ? "cc-exp" : null;
    if (POSTAL_RE.test(h.combined)) return "postal";
    if (COUNTRY_RE.test(h.combined)) return "country";
    return null;
  }

  const ofCard = (role) => role !== null && role.startsWith("cc-");

  function luhnValid(raw) {
    const digits = raw.replace(/[\s-]+/g, "");
    if (!/^\d{13,19}$/.test(digits)) return false;
    let sum = 0;
    let dbl = false;
    for (let i = digits.length - 1; i >= 0; i--) {
      let d = digits.charCodeAt(i) - 48;
      if (dbl) {
        d *= 2;
        if (d > 9) d -= 9;
      }
      sum += d;
      dbl = !dbl;
    }
    return sum % 10 === 0;
  }

  function parseExpiry(raw) {
    const text = String(raw || "").trim();
    const m = text.match(/^(\d{1,2})\s*[/\-.\s]\s*(\d{4}|\d{2})$/) || text.match(/^(\d{2})(\d{4}|\d{2})$/);
    if (!m) return null;
    const month = Number.parseInt(m[1], 10);
    let year = Number.parseInt(m[2], 10);
    if (year < 100) year += 2000;
    if (month < 1 || month > 12 || year < 2000 || year > 2100) return null;
    return { month, year };
  }

  const MONTHS = ["jan", "feb", "mar", "apr", "ma[yi]", "jun", "jul", "a[ug]", "sep", "o[ck]t", "nov", "de[cs]"];
  function monthOf(text) {
    const number = /^\s*0?(1[0-2]|[1-9])(?!\d)/.exec(text);
    if (number) return Number(number[1]);
    return MONTHS.findIndex((name) => new RegExp(`^\\s*${name}`, "i").test(text)) + 1;
  }
  function yearOf(text) {
    const found = /(?:^|\D)(20\d{2}|\d{2})(?!\d)/.exec(text);
    if (!found) return 0;
    const year = Number(found[1]);
    return year < 100 ? year + 2000 : year;
  }

  const chosen = (el) =>
    el instanceof HTMLSelectElement ? el.selectedOptions[0]?.textContent || valOf(el) : valOf(el);

  // What is there of a card in these fields. The code is read with the rest
  // only here, as the form is sent, and kept by nobody who did not ask for it.
  function readCard(controls) {
    const card = { pan: "", name: "", month: 0, year: 0, code: "", postal: "", country: "" };
    const parts = [];
    for (const c of controls) {
      const role = cardRole(c);
      const v = valOf(c).trim();
      if (role === null || v === "") continue;
      if (role === "cc-number") {
        if (luhnValid(v)) card.pan = v.replace(/[\s-]+/g, "");
        else if (/^\d{3,7}$/.test(v)) parts.push(v);
      } else if (role === "cc-name") card.name = v.slice(0, 256);
      else if (role === "cc-csc") card.code = /^\d{3,4}$/.test(v) ? v : "";
      else if (role === "cc-exp") {
        const parsed = parseExpiry(v);
        if (parsed) Object.assign(card, parsed);
      } else if (role === "cc-exp-month") card.month = monthOf(v) || monthOf(chosen(c));
      else if (role === "cc-exp-year") card.year = yearOf(v) || yearOf(chosen(c));
      else if (role === "postal") card.postal = v.slice(0, 16);
      else if (role === "country") card.country = /^[a-z]{2}$/i.test(v) ? v.toUpperCase() : "";
    }
    if (card.pan === "" && parts.length > 1 && luhnValid(parts.join(""))) card.pan = parts.join("");
    return card;
  }

  const bare = (text) => text.replace(/\D+/g, "");

  // Writes the first of `ways` the field keeps. A field that formats what is
  // typed may take digits alone, or only what already looks as it would.
  function setMasked(el, ways, kept) {
    for (const way of ways) {
      if (el.maxLength > 0 && way.length > el.maxLength) continue;
      if (setVal(el, way) && kept.includes(bare(valOf(el)))) return true;
    }
    return false;
  }

  function choose(el, fits) {
    const option = Array.from(el.options).find((one) => !one.disabled && one.value !== "" && fits(one));
    return option ? setVal(el, option.value) : false;
  }

  function fillExpiry(el, mm, yyyy) {
    const yy = yyyy.slice(-2);
    const h = cardHint(el);
    const long = /y{4}|t{4}|a{4}|j{4}/.test(h.combined) || (el.maxLength === 7 && !/\s\/\s/.test(h.ph));
    const spaced = /\s[/\-]\s/.test(h.ph);
    const dash = /m\s*-\s*[yta]/.test(h.ph);
    const mark = dash ? "-" : "/";
    const short = [spaced ? `${mm} ${mark} ${yy}` : `${mm}${mark}${yy}`, `${mm}${yy}`, `${mm} / ${yy}`, `${mm}/${yy}`];
    const full = [spaced ? `${mm} ${mark} ${yyyy}` : `${mm}${mark}${yyyy}`, `${mm}${yyyy}`];
    const ways = long ? [...full, ...short] : [...short, ...full];
    return setMasked(el, ways, long ? [`${mm}${yyyy}`, `${mm}${yy}`] : [`${mm}${yy}`, `${mm}${yyyy}`]);
  }

  function fillCountry(el, code) {
    if (el instanceof HTMLInputElement) return el.maxLength === 2 ? setVal(el, code) : false;
    const names = [];
    for (const language of ["en", "id"]) {
      try {
        names.push(new Intl.DisplayNames([language], { type: "region" }).of(code).toLowerCase());
      } catch (_) {}
    }
    return choose(
      el,
      (one) => one.value.toUpperCase() === code || names.includes((one.textContent || "").trim().toLowerCase()),
    );
  }

  // Fills what these fields take of a card; whether any took something.
  // `beside` fills only who and where, for a page whose card fields stand in
  // a frame of the company that takes the payment.
  function fillCard(controls, card, beside) {
    const fields = controls.filter(isVisibleInput).map((el) => ({ el, role: cardRole(el) }));
    const mm = String(card.expMonth || "").padStart(2, "0");
    const yyyy = String(card.expYear || "");
    let filled = false;
    const took = (ok) => {
      filled = ok || filled;
    };
    const numbers = fields.filter((field) => field.role === "cc-number");
    for (const { el, role } of fields) {
      if (!beside && (role === "cc-number" || role === "cc-csc") && !isInSight(el)) continue;
      if (role === "cc-name" && card.cardholderName) took(setVal(el, card.cardholderName));
      else if (role === "postal" && card.postal) took(setVal(el, card.postal));
      else if (role === "country" && card.country) took(fillCountry(el, card.country));
      if (beside) continue;
      if (role === "cc-number" && card.pan) {
        const parts = numbers.length > 1 && numbers.length * 4 >= card.pan.length && el.maxLength > 0 && el.maxLength < 8;
        const at = numbers.findIndex((field) => field.el === el);
        if (parts) {
          const part = card.pan.slice(at * 4, at === numbers.length - 1 ? undefined : at * 4 + 4);
          took(part !== "" && setVal(el, part));
        } else took(setMasked(el, [card.pan, card.pan.replace(/(\d{4})(?=\d)/g, "$1 ")], [card.pan]));
      } else if (role === "cc-csc" && card.code) took(setMasked(el, [card.code], [card.code]));
      else if (role === "cc-exp" && mm && yyyy) took(fillExpiry(el, mm, yyyy));
      else if (role === "cc-exp-month" && mm) {
        const month = Number(mm);
        if (el instanceof HTMLSelectElement) {
          took(choose(el, (one) => monthOf(one.value) === month || monthOf(one.textContent || "") === month));
        } else took(setMasked(el, [mm], [mm, String(month)]));
      } else if (role === "cc-exp-year" && yyyy) {
        const yy = yyyy.slice(-2);
        if (el instanceof HTMLSelectElement) {
          took(choose(el, (one) => yearOf(one.value) === Number(yyyy) || yearOf(one.textContent || "") === Number(yyyy)));
        } else {
          const short = el.maxLength === 2 || /(^|[^y])yy(?!y)/.test(cardHint(el).ph);
          took(setMasked(el, short ? [yy] : [yyyy, yy], [yy, yyyy]));
        }
      }
    }
    return filled;
  }
