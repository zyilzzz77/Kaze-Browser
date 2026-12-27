import { afterEach, beforeEach, expect, test } from "vitest";
import { userEvent } from "vitest/browser";
import { installPageScript, type PageScript, type Told } from "./script-source";

let api: PageScript;
let installed = 0;
let page: HTMLElement;

const told = (kind?: string) =>
  (JSON.parse(api.drain()) as Told[]).filter((event) => !kind || event.kind === kind);
const at = <T extends HTMLElement = HTMLInputElement>(selector: string) =>
  page.querySelector<T>(selector)!;
/** Types as a person would: the field is focused and its value set. */
function type(selector: string, value: string) {
  at(selector).focus();
  at(selector).value = value;
}
function show(html: string) {
  page.innerHTML = html;
}

beforeEach(() => {
  // Every script installed on this page keeps listening; each test reads its own.
  api = installPageScript(`__zephium_af_login_${++installed}__`);
  page = document.createElement("div");
  document.body.append(page);
});
afterEach(() => page.remove());

test("fields without a form, each in boxes of its own, are one login", () => {
  show(`<div class="card">
    <div><div><span>Phone, username or email</span><input id="u" aria-label="Phone number, username, or email"></div></div>
    <div><div><input id="p" type="password" aria-label="Password"></div></div>
    <div><div role="button" id="go">Log in</div></div>
  </div>`);
  type("#u", "ann");
  expect(told("focus").at(-1)).toMatchObject({ category: "password", fieldKey: "username" });
  type("#p", "one");
  at("#go").click();
  expect(told("login_submit")).toEqual([
    { kind: "login_submit", username: "ann", password: "one" },
  ]);
});

for (const [name, html] of [
  ["an email", `<input id="u" type="email" name="email">`],
  ["a phone number", `<input id="u" type="tel" name="no_hp" placeholder="Nomor HP">`],
  ["a username", `<input id="u" type="text" name="session[username_or_email]">`],
] as const) {
  test(`${name} and a password are kept however they are sent`, () => {
    for (const send of ["submit", "enter", "click"] as const) {
      show(`<form>${html}<input id="p" type="password"><button id="go">Masuk</button></form>`);
      at<HTMLFormElement>("form").addEventListener("submit", (event) => event.preventDefault());
      type("#u", "ann@example.com");
      type("#p", `pw-${send}`);
      if (send === "submit") at<HTMLFormElement>("form").requestSubmit();
      if (send === "click") at("#go").click();
      if (send === "enter")
        at("#p").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      expect(told("login_submit"), send).toEqual([
        { kind: "login_submit", username: "ann@example.com", password: `pw-${send}` },
      ]);
    }
  });
}

test("a password as long as the last one is still another password", () => {
  show(`<form><input id="u" type="email"><input id="p" type="password"></form>`);
  const form = at<HTMLFormElement>("form");
  type("#u", "a@b.c");
  for (const password of ["abc123", "abc123", "xyz789"]) {
    type("#p", password);
    form.dispatchEvent(new Event("submit", { bubbles: true }));
  }
  expect(told("login_submit").map((event) => event.password)).toEqual(["abc123", "xyz789"]);
});

test("an app that takes the password field away has sent it", async () => {
  show(`<div><input id="u" name="login"><div><input id="p" type="password"></div></div>`);
  type("#u", "ann");
  type("#p", "gone");
  told();
  at("#p").parentElement!.remove();
  await new Promise((done) => setTimeout(done));
  expect(told("login_submit")).toEqual([
    { kind: "login_submit", username: "ann", password: "gone" },
  ]);
});

test("a login in steps tells its name first and its password after", () => {
  show(`<div><input id="u" type="email" autocomplete="username webauthn" name="identifier">
    <button type="button" id="help">Forgot email?</button><button type="button" id="next">Next</button></div>`);
  type("#u", "ann@example.com");
  at("#help").click();
  expect(told("login_identifier")).toEqual([]);
  at("#next").click();
  expect(told("login_identifier")).toEqual([
    { kind: "login_identifier", username: "ann@example.com" },
  ]);
  show(
    `<div><input type="password" id="p" name="Passwd"><button type="button" id="next">Next</button></div>`,
  );
  type("#p", "step two");
  at("#next").click();
  expect(told("login_submit")).toEqual([
    { kind: "login_submit", username: "", password: "step two" },
  ]);
  // Where the second step carries the name along unseen, it is read from there.
  show(`<form><input type="email" name="email" value="kim@example.com" style="display:none">
    <input type="password" id="p"></form>`);
  type("#p", "three");
  at("form").dispatchEvent(new Event("submit", { bubbles: true }));
  expect(told("login_submit")).toEqual([
    { kind: "login_submit", username: "kim@example.com", password: "three" },
  ]);
});

test("showing a password is not sending it, and shown it is still one", () => {
  show(`<form><input id="u" type="email" name="email"><input id="p" type="password" name="field2">
    <button type="button" id="show" aria-label="Show password"></button>
    <button id="eye">Lihat sandi</button></form>`);
  at<HTMLFormElement>("form").addEventListener("submit", (event) => event.preventDefault());
  type("#u", "a@b.c");
  type("#p", "visible");
  at("#show").click();
  expect(told("login_submit")).toEqual([]);
  at("#p").type = "text";
  at("form").dispatchEvent(new Event("submit", { bubbles: true }));
  const events = told();
  expect(events.filter((event) => event.kind === "login_submit")).toEqual([
    { kind: "login_submit", username: "a@b.c", password: "visible" },
  ]);
  const answers = events.filter((event) => event.kind !== "login_submit");
  expect(JSON.stringify(answers)).not.toContain("visible");
});

test("of several passwords the new one is kept", () => {
  for (const [fields, kept] of [
    [
      `<input type="password" value="old"><input type="password" value="new"><input type="password" value="new">`,
      "new",
    ],
    [`<input type="password" value="old"><input type="password" value="fresh">`, "fresh"],
    [`<input type="password" value="made"><input type="password" value="made">`, "made"],
    [
      `<input type="password" value="x" autocomplete="new-password"><input type="password" value="y" autocomplete="current-password">`,
      "x",
    ],
  ] as const) {
    show(`<form><input type="email" value="a@b.c">${fields}</form>`);
    at("form").dispatchEvent(new Event("submit", { bubbles: true }));
    expect(told("login_submit").map((event) => event.password)).toEqual([kept]);
  }
});

test("codes, puzzles and searches are no part of a login", () => {
  show(`<form><input type="search" name="q" value="shoes"></form>
    <form><input name="otp" autocomplete="one-time-code" value="123456"></form>
    <form><input type="password" autocomplete="one-time-code" value="654321"></form>
    <form><input name="captcha_code" value="xk2f"></form>
    <form><input name="search_user" role="searchbox" value="ann"></form>`);
  for (const form of page.querySelectorAll("form"))
    form.dispatchEvent(new Event("submit", { bubbles: true }));
  expect(told("login_submit")).toEqual([]);
  expect(told("login_identifier")).toEqual([]);
});

test("a filled field hears what a typed one does, in order", () => {
  show(`<form><input id="u" type="email"><input id="p" type="password"></form>`);
  const heard: string[] = [];
  for (const name of ["focus", "focusin", "input", "change", "blur", "focusout"])
    at("#p").addEventListener(name, () => heard.push(name));
  at("#u").focus();
  told();
  expect(api.fill({ kind: "password", username: "a@b.c", password: "filled" })).toBe("filled");
  expect([at("#u").value, at("#p").value]).toEqual(["a@b.c", "filled"]);
  expect(heard).toEqual(["focus", "focusin", "input", "change", "blur", "focusout"]);
  expect(told()).toEqual([]);
  expect(document.activeElement).toBe(at("#u"));
});

test("a step with only a name takes the name, and no field out of sight is filled", () => {
  show(`<div><input id="u" type="email" name="identifier"></div>`);
  at("#u").focus();
  expect(told("focus").at(-1)).toMatchObject({
    category: "password",
    fieldKey: "username",
    formKey: "identifier",
  });
  expect(api.fill({ kind: "password", username: "a@b.c", password: "x" })).toBe("filled");
  expect(at("#u").value).toBe("a@b.c");

  for (const style of [
    "display:none",
    "visibility:hidden",
    "opacity:0",
    "position:absolute;left:-9999px",
    "position:absolute;top:-9999px",
  ]) {
    show(
      `<form><input id="u" type="email"><div style="${style}"><input id="p" type="password"></div></form>`,
    );
    at("#u").focus();
    api.fill({ kind: "password", username: "a@b.c", password: "leaked" });
    expect(at("#p").value, style).toBe("");
  }
});

test("the page is watched only while a password waits to be sent", async () => {
  const Native = globalThis.MutationObserver;
  const watching = new Set<MutationObserver>();
  let heard = 0;
  globalThis.MutationObserver = class extends Native {
    constructor(callback: MutationCallback) {
      super((records, observer) => {
        heard += 1;
        callback(records, observer);
      });
    }
    override observe(target: Node, options?: MutationObserverInit) {
      watching.add(this);
      super.observe(target, options);
    }
    override disconnect() {
      watching.delete(this);
      super.disconnect();
    }
  };
  try {
    api = installPageScript(`__zephium_af_login_${++installed}__`);
  } finally {
    globalThis.MutationObserver = Native;
  }
  const changed = async () => {
    page.append(document.createElement("i"));
    await new Promise((done) => setTimeout(done));
  };

  // A page without a login, or on the step that asks for a name, is let be.
  show(`<input id="q" type="search"><form><input id="u" type="email" name="email"></form>`);
  at("#q").focus();
  type("#u", "ann@example.com");
  await changed();
  expect([watching.size, heard]).toEqual([0, 0]);

  // Its next step asks for the password.
  show(`<form><input id="p" type="password"><button id="go">Next</button></form>`);
  at<HTMLFormElement>("form").addEventListener("submit", (event) => event.preventDefault());
  type("#p", "wrong");
  expect(watching.size).toBe(1);
  at("#go").click();
  expect(told("login_submit").at(-1)).toMatchObject({ password: "wrong" });
  // Told, there is nothing left to wait for.
  expect(watching.size).toBe(0);
  heard = 0;
  await changed();
  expect(heard).toBe(0);

  // Refused and typed again, it is waited for again, until the page takes it.
  at("#p").value = "right";
  at("#p").dispatchEvent(new Event("input", { bubbles: true }));
  expect(watching.size).toBe(1);
  at("form").remove();
  await new Promise((done) => setTimeout(done));
  expect(told("login_submit")).toMatchObject([{ password: "right" }]);
  expect(watching.size).toBe(0);

  // Leaving the page ends it as well.
  show(`<form><input id="p" type="password"></form>`);
  type("#p", "last");
  expect(watching.size).toBe(1);
  window.dispatchEvent(new PageTransitionEvent("pagehide"));
  expect(told("login_submit")).toMatchObject([{ password: "last" }]);
  expect(watching.size).toBe(0);
});

test("a page cannot narrow the list of accounts by itself", async () => {
  show(`<form><input id="u" type="email" name="email"><input id="p" type="password"></form>`);
  at("#u").focus();
  told("focus");
  at("#u").value = "kim";
  at("#u").dispatchEvent(new Event("input", { bubbles: true }));
  expect(told("focus")).toEqual([]);
  await userEvent.type(at("#u"), "m");
  expect(told("focus").at(-1)).toMatchObject({ query: "kimm" });
});
