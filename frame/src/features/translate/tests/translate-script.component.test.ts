import { afterEach, beforeEach, expect, test } from "vitest";

const [source = ""] = Object.values(
  import.meta.glob<string>("../../../../../crates/zephium-engine/src/host/translate_script.js", {
    query: "?raw",
    import: "default",
    eager: true,
  }),
);

type Item = [number, string];
type Collected = { items: Item[]; more: boolean };
type Probe = { lang: string; optedOut: boolean; text: string };

const run = <T>(op: string, arg: unknown = {}): T =>
  (new Function(`return (${source}\n)`)() as (op: string, arg: unknown) => T)(op, arg);
const collect = (restart = true, items = 100, chars = 10_000) =>
  run<Collected>("collect", { restart, items, chars });
const apply = (items: Item[], rtl = false) => run<number>("apply", { items, rtl });
const show = (translated: boolean) => run<boolean>("show", { translated });
const texts = ({ items }: Collected) => items.map(([, text]) => text);
/** Everything there is to translate, in capitals. */
const shout = (rtl = false) =>
  apply(
    collect().items.map(([id, text]) => [id, text.toUpperCase()]),
    rtl,
  );

const root = document.documentElement;
let page: HTMLElement;

function render(html: string) {
  page.innerHTML = html;
}

beforeEach(() => {
  page = document.createElement("main");
  document.body.append(page);
});

afterEach(() => {
  page.remove();
  document.querySelectorAll("meta[name=google]").forEach((meta) => meta.remove());
  for (const el of [root, document.body]) {
    el.removeAttribute("translate");
    el.classList.remove("notranslate");
  }
  root.lang = "";
  delete (globalThis as Record<string, unknown>).zephiumTranslate;
});

test("only text a person reads is taken", () => {
  render(`
    <p>One <b>two</b></p><p>12 – 30</p>
    <script>var three</script><style>.four{}</style><noscript>five</noscript>
    <pre>six</pre><p><code>seven</code><kbd>eight</kbd></p>
    <textarea>nine</textarea><input value="ten"><select><option>eleven</option></select>
    <svg><text>twelve</text></svg><iframe srcdoc="thirteen"></iframe>
    <div contenteditable="true">fourteen <span>fifteen</span></div>
    <p translate="no">sixteen</p><p class="notranslate">seventeen</p>
    <p style="display:none">eighteen</p><p style="visibility:hidden">nineteen</p>`);
  expect(texts(collect())).toEqual(["One ", "two"]);
});

test("a page's own opt-out holds back the offer, not a person who asks", () => {
  render("<p>Hello</p>");
  root.lang = "en-GB";
  expect(run<Probe>("probe")).toMatchObject({ lang: "en-GB", optedOut: false });
  document.body.classList.add("notranslate");
  expect(run<Probe>("probe").optedOut).toBe(true);
  document.body.classList.remove("notranslate");
  root.setAttribute("translate", "no");
  expect(run<Probe>("probe").optedOut).toBe(true);
  expect(texts(collect())).toEqual(["Hello"]);
  root.removeAttribute("translate");
  const meta = document.createElement("meta");
  meta.name = "google";
  meta.content = "notranslate";
  document.head.append(meta);
  expect(run<Probe>("probe").optedOut).toBe(true);
});

test("looking leaves nothing behind and reads what the page is about first", () => {
  render(`<p>${"word ".repeat(600)}</p>`);
  const probe = run<Probe>("probe");
  expect(probe.text.startsWith("word")).toBe(true);
  expect(probe.text.length).toBeLessThanOrEqual(1200);
  expect("zephiumTranslate" in globalThis).toBe(false);
});

test("what is in view comes first, then what lies below", () => {
  render(`<div style="position:absolute;top:9000px">far</div>
    <div style="position:absolute;top:4000px">below</div><p>here</p>`);
  expect(texts(collect())).toEqual(["here", "below", "far"]);
});

test("parts keep to their limits, and an over-long text still goes alone", () => {
  render(`<p>aaaa</p><p>bbbb</p><p>${"c".repeat(50)}</p><p>${"d".repeat(8001)}</p>`);
  expect(collect(true, 1)).toMatchObject({ items: [[1, "aaaa"]], more: true });
  expect(texts(collect(false, 9, 6))).toEqual(["bbbb"]);
  const last = collect(false, 9, 6);
  expect(texts(last)).toEqual(["c".repeat(50)]);
  expect(collect(false)).toEqual({ items: [], more: false });
});

test("open shadow roots are part of the page", () => {
  render("<div></div>");
  const host = page.querySelector("div")!;
  host.attachShadow({ mode: "open" }).innerHTML = "bare <p>inside</p>";
  expect(texts(collect()).sort()).toEqual(["bare ", "inside"]);
  shout();
  expect(host.shadowRoot!.textContent).toBe("BARE INSIDE");
  show(false);
  expect(host.shadowRoot!.textContent).toBe("bare inside");
});

test("the original comes back to the letter, and nothing was added", () => {
  const html = `<p>One <b>two</b> &amp; three</p><ul><li>four</li></ul>`;
  render(html);
  const nodes = page.querySelectorAll("*").length;
  expect(shout()).toBe(4);
  expect(page.textContent).toBe("ONE TWO & THREEFOUR");
  expect(page.querySelectorAll("*").length).toBe(nodes);
  show(false);
  expect(page.innerHTML).toBe(html);
  show(true);
  expect(page.textContent).toBe("ONE TWO & THREEFOUR");
});

test("markup in a translation stays text", () => {
  render("<p>Hello</p>");
  const id = collect().items[0]![0];
  apply([[id, "<img src=x onerror=alert(1)>"]]);
  expect(page.querySelector("img")).toBeNull();
  expect(page.textContent).toBe("<img src=x onerror=alert(1)>");
});

test("what the page changed or removed meanwhile is left alone", () => {
  render("<p>one</p><p>two</p><p>three</p>");
  const { items } = collect();
  page.children[0]!.firstChild!.nodeValue = "changed";
  page.children[1]!.remove();
  expect(apply(items.map(([id]) => [id, "X"]))).toBe(1);
  expect(page.textContent).toBe("changedX");
  page.lastElementChild!.firstChild!.nodeValue = "newer";
  show(false);
  expect(page.textContent).toBe("changednewer");
});

test("a second look takes only what is new", () => {
  render("<p>one</p>");
  shout();
  expect(collect().items).toEqual([]);
  page.insertAdjacentHTML("beforeend", "<p>late</p>");
  expect(texts(collect())).toEqual(["late"]);
});

test("another language starts from the page's own text", () => {
  render("<p>one</p>");
  shout();
  show(false);
  const { items } = collect();
  expect(items.map(([, text]) => text)).toEqual(["one"]);
  apply(items.map(([id]) => [id, "eins"]));
  show(false);
  expect(page.textContent).toBe("one");
});

test("an id is used once, and one never given does nothing", () => {
  render("<p>one</p>");
  const id = collect().items[0]![0];
  expect(
    apply([
      [id, "a"],
      [id, "b"],
      [999, "c"],
    ]),
  ).toBe(1);
  expect(page.textContent).toBe("a");
});

test("only what runs the other way gets a direction, and loses it again", () => {
  render(`<p>one</p><p dir="ltr">two</p><p dir="rtl">three</p>`);
  const html = page.innerHTML;
  shout(true);
  const dirs = () => [...page.querySelectorAll("p")].map((p) => p.getAttribute("dir"));
  expect(dirs()).toEqual(["auto", "ltr", "rtl"]);
  expect(root.hasAttribute("dir")).toBe(false);
  show(false);
  expect(page.innerHTML).toBe(html);
  show(true);
  expect(dirs()).toEqual(["auto", "ltr", "rtl"]);
  show(false);
  shout(false);
  expect(dirs()).toEqual([null, "ltr", "rtl"]);
});
