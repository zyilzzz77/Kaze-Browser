import { afterEach, beforeEach, expect, test } from "vitest";
import { inFrame, installPageScript, type PageScript, type Told } from "./script-source";

let api: PageScript;
let installed = 0;
let page: HTMLElement;

const told = (kind?: string) =>
  (JSON.parse(api.drain()) as Told[]).filter((event) => !kind || event.kind === kind);
const at = <T extends HTMLElement = HTMLInputElement>(selector: string) =>
  page.querySelector<T>(selector)!;
const show = (html: string) => (page.innerHTML = html);
const CARD = {
  kind: "payment",
  pan: "4242424242424242",
  cardholderName: "Ann Example",
  expMonth: 8,
  expYear: 2029,
  code: "123",
  postal: "10110",
  country: "ID",
};

beforeEach(() => {
  api = installPageScript(`__zephium_af_card_${++installed}__`);
  page = document.createElement("div");
  document.body.append(page);
});
afterEach(() => page.remove());

test.each([
  ["MM/YY", 5, "08/29"],
  ["MM / YY", -1, "08 / 29"],
  ["MM/YYYY", 7, "08/2029"],
  ["MMYY", 4, "0829"],
  ["BB/TT", 5, "08/29"],
  ["", -1, "08/29"],
])("an expiry asked for as %j is filled so", (placeholder, length, expected) => {
  show(`<form><input id="n" autocomplete="cc-number"><input id="e" name="cardExpiry"
    placeholder="${placeholder}" ${length > 0 ? `maxlength="${length}"` : ""}></form>`);
  at("#n").focus();
  expect(told("focus").at(-1)).toMatchObject({
    category: "payment",
    fieldKey: "cc-number",
    query: "",
  });
  expect(api.fill(CARD)).toBe("filled");
  expect([at("#n").value, at("#e").value]).toEqual(["4242424242424242", expected]);
});

test("months and years in lists are chosen however they are written", () => {
  for (const [months, month] of [
    [`<option value="7">7</option><option value="8">8</option>`, "8"],
    [`<option value="07">07</option><option value="08">08</option>`, "08"],
    [`<option value="x7">Jul</option><option value="x8">Aug</option>`, "x8"],
    [`<option value="a">07 - Juli</option><option value="b">08 - Agustus</option>`, "b"],
  ] as const) {
    show(`<form><input id="n" name="nomor_kartu"><select id="m" name="exp_month"><option value="">MM</option>${months}</select>
      <select id="y" name="exp_year"><option value="">YY</option><option value="28">2028</option><option value="29">2029</option></select></form>`);
    at("#n").focus();
    expect(api.fill(CARD)).toBe("filled");
    expect([at("#m").value, at("#y").value]).toEqual([month, "29"]);
  }
});

test("a field that formats as it is typed keeps the whole number", () => {
  show(`<form><input id="n" name="cardNumber" maxlength="19"><input id="e" name="expiry" placeholder="MM / YY">
    <input id="c" name="cardCvv" type="password"></form>`);
  at("#n").addEventListener("input", () => {
    at("#n").value = at("#n")
      .value.replace(/\D/g, "")
      .replace(/(\d{4})(?=\d)/g, "$1 ");
  });
  at("#e").addEventListener("input", () => {
    const digits = at("#e").value.replace(/\D/g, "").slice(0, 4);
    at("#e").value = digits.length > 2 ? `${digits.slice(0, 2)} / ${digits.slice(2)}` : digits;
  });
  at("#c").focus();
  expect(told("focus").at(-1)).toMatchObject({ category: "payment", fieldKey: "cc-csc" });
  expect(api.fill(CARD)).toBe("filled");
  expect([at("#n").value, at("#e").value, at("#c").value]).toEqual([
    "4242 4242 4242 4242",
    "08 / 29",
    "123",
  ]);
});

test("the whole checkout is filled, a missing code and hidden fields left alone", () => {
  show(`<form><input id="n" autocomplete="cc-number"><input id="h" autocomplete="cc-name">
    <input id="e" autocomplete="cc-exp"><input id="c" autocomplete="cc-csc">
    <input id="z" autocomplete="billing postal-code">
    <select id="k" autocomplete="country"><option value="">-</option><option value="1">Malaysia</option><option value="2">Indonesia</option></select>
    <div style="opacity:0"><input id="trap" name="card_number2"></div></form>`);
  at("#n").focus();
  expect(api.fill({ ...CARD, code: "" })).toBe("filled");
  expect(["#n", "#h", "#e", "#c", "#z", "#k", "#trap"].map((id) => at(id).value)).toEqual([
    "4242424242424242",
    "Ann Example",
    "08/29",
    "",
    "10110",
    "2",
    "",
  ]);
});

test("a card is told once it is sent, with or without a name, its fields in boxes of their own", () => {
  show(`<main><div><div><input id="n" name="cardnumber" value="4242 4242 4242 4242"></div>
    <div><input id="e" placeholder="MM/YY" value="08/29"></div><div><input id="c" name="cvc" value="123"></div></div>
    <div><button type="button" id="pay">Bayar sekarang</button></div></main>`);
  at("#n").focus();
  told();
  at("#pay").click();
  const [sent, ...more] = told("card_submit");
  expect(more).toEqual([]);
  expect(sent).toMatchObject({
    pan: "4242424242424242",
    month: 8,
    year: 2029,
    name: "",
    code: "123",
  });
  // A phone, identity or order number is no card.
  for (const value of ["081234567890", "3174012345678902", "4242424242424241"]) {
    show(
      `<form><input name="cardnumber" value="${value}"><input name="expiry" value="08/29"></form>`,
    );
    at("form").dispatchEvent(new Event("submit", { bubbles: true }));
    expect(told("card_submit"), value).toEqual([]);
  }
});

test("what a card form asks is never kept as a general answer", () => {
  show(`<form><input name="cardnumber" value="4242424242424242"><input name="expiry" value="08/29">
    <input name="cvv" value="987"><input name="city" value="Jakarta"></form>`);
  at("form").dispatchEvent(new Event("submit", { bubbles: true }));
  const answers = JSON.stringify(told("form_submit"));
  expect(answers).toContain("Jakarta");
  for (const kept of ["987", "4242", "08/29"]) expect(answers).not.toContain(kept);
});

async function frameOf(html: string): Promise<HTMLIFrameElement> {
  const frame = document.createElement("iframe");
  // The document is the given one; the address is what the page knows it by.
  frame.srcdoc = html;
  frame.src = `https://js.stripe.com/${page.querySelectorAll("iframe").length}`;
  const loaded = new Promise((done) => frame.addEventListener("load", done, { once: true }));
  at("#frames").append(frame);
  await loaded;
  return frame;
}

test("only frames the person can see are named, and no covered field takes a number", async () => {
  show(`<div id="frames"></div>`);
  const srcs = ["seen", "small", "clear", "away", "under", "twice", "twice"];
  for (const [index, name] of srcs.entries()) {
    const frame = document.createElement("iframe");
    frame.src = `about:blank#${name}`;
    frame.width = frame.height = "120";
    if (name === "small") frame.width = "4";
    if (name === "clear") frame.style.opacity = "0";
    if (name === "away") frame.style.cssText = "position:absolute;left:-9999px";
    if (index === 6) frame.style.visibility = "hidden";
    const box = document.createElement("div");
    box.style.cssText = "position:relative;float:left;width:124px;height:124px";
    box.append(frame);
    if (name === "under") {
      const cover = document.createElement("div");
      cover.style.cssText = "position:absolute;inset:0;background:Canvas";
      box.append(cover);
    }
    at("#frames").append(box);
  }
  expect(JSON.parse(api.frames())).toEqual(["about:blank#seen"]);

  show(`<form><div style="position:relative"><span><input id="n" name="cardnumber"></span>
    <div style="position:absolute;inset:0;background:Canvas"></div></div>
    <input id="e" name="expiry"></form>`);
  at("#e").focus();
  api.fill(CARD);
  expect([at("#n").value, at("#e").value]).toEqual(["", "08/29"]);

  // A cover right beside the field hides it as well; its own label does not,
  // and a field further down is brought into view.
  const cover = "position:absolute;inset:0;background:Canvas";
  for (const [field, takes] of [
    [
      `<div style="position:relative"><input id="n" name="cardnumber"><i style="${cover}"></i></div>`,
      false,
    ],
    [
      `<div style="position:relative"><input id="n" name="cardnumber"><label for="n" style="${cover}">Card</label></div>`,
      true,
    ],
    [`<div style="height:3000px"></div><input id="n" name="cardnumber">`, true],
    [`<div style="position:fixed;top:5000px"><input id="n" name="cardnumber"></div>`, false],
  ] as const) {
    show(`<form><input id="e" name="expiry">${field}</form>`);
    at("#e").focus();
    api.fill(CARD);
    expect(at("#n").value, field).toBe(takes ? CARD.pan : "");
  }
});

test("fields split among a payment company's frames are one card", async () => {
  show(
    `<form><input id="h" autocomplete="cc-name"><input id="z" name="zip"><div id="frames"></div><button id="go">Pay</button></form>`,
  );
  at<HTMLFormElement>("form").addEventListener("submit", (event) => event.preventDefault());
  const frames = [
    await frameOf(`<input name="cardnumber" autocomplete="cc-number">`),
    await frameOf(`<input name="exp-date" placeholder="MM / YY">`),
    await frameOf(`<input name="cvc">`),
  ];
  frames[1]!.contentDocument!.querySelector("input")!.focus();
  frames[1]!.focus();
  window.dispatchEvent(new Event("blur"));
  await expect.poll(() => told("frame_focus").length).toBeGreaterThan(0);

  const filled = frames.map((frame) => inFrame(frame.contentWindow!, "fill", CARD));
  expect(filled).toEqual(["filled", "filled", "filled"]);
  // The page itself is given only the name and the place, never the number.
  expect(
    api.fill({ kind: "payment", beside: true, cardholderName: "Ann Example", postal: "10110" }),
  ).toBe("filled");
  expect([at("#h").value, at("#z").value]).toEqual(["Ann Example", "10110"]);
  expect(page.innerHTML).not.toContain("4242");

  const read = frames.map(
    (frame) => JSON.parse(inFrame(frame.contentWindow!, "read")) as Record<string, unknown>,
  );
  expect(read[0]).toMatchObject({ pan: "4242424242424242", month: 0, code: "" });
  expect(read[1]).toMatchObject({ pan: "", month: 8, year: 2029 });
  expect(read[2]).toMatchObject({ code: "123" });
  told();
  at("#go").click();
  expect(told("frames_sent")[0]).toMatchObject({ name: "Ann Example", postal: "10110", pan: "" });
  // A document of any other origin than the one native looked up gets nothing.
  const swapped = frames[0]!.contentDocument!.querySelector("input")!;
  swapped.value = "";
  expect(inFrame(frames[0]!.contentWindow!, "fill", CARD, "https://js.stripe.com")).toBe("none");
  expect(swapped.value).toBe("");
  // Looking leaves nothing behind for the frame's own scripts to find.
  expect(Object.keys(frames[0]!.contentWindow!).filter((key) => /zephium/i.test(key))).toEqual([]);
});
