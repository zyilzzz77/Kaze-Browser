import { expect, test } from "vitest";
import type { SavedLoginView } from "$shared/ipc/bindings";
import { groupLogins, initialOf, isMachine, searchLogins } from "../lib/saved-logins";

let made = 0;
const login = (origin: string, username = ""): SavedLoginView => ({
  id: `L${++made}`,
  origin,
  host: new URL(origin).hostname,
  username,
  updated_at: 1,
  last_used_at: null,
  use_count: 0,
});

test("the logins of one site stand together where its first one stood", () => {
  const list = [
    login("https://a.example", "one"),
    login("http://localhost:3000", "dev"),
    login("https://www.a.example", "two"),
    login("http://localhost:8080"),
    login("http://localhost:3000", "root"),
    login("https://b.example"),
  ];
  const groups = groupLogins(list);
  expect(groups.map(({ site, logins }) => [site, logins.map((one) => one.username)])).toEqual([
    ["a.example", ["one", "two"]],
    ["localhost", ["dev", "", "root"]],
    ["b.example", [""]],
  ]);
  expect(groups.map((group) => group.mixed)).toEqual([true, true, false]);
  // Subdomains are sites of their own.
  expect(groupLogins([login("https://x.a.example"), login("https://a.example")])).toHaveLength(2);
  expect(groupLogins([])).toEqual([]);
});

test("a search reads the site, its address and the name, whatever their case", () => {
  const list = [login("https://GitHub.com", "octocat"), login("http://localhost:3000", "Ann")];
  const found = (typed: string) => searchLogins(list, typed).map((one) => one.username);
  expect(found("")).toEqual(["octocat", "Ann"]);
  expect(found(" github ")).toEqual(["octocat"]);
  expect(found(":3000")).toEqual(["Ann"]);
  expect(found("ANN")).toEqual(["Ann"]);
  expect(found("nobody")).toEqual([]);
});

test("this computer and bare addresses are told from named sites", () => {
  for (const site of ["localhost", "app.localhost", "127.0.0.1", "192.168.1.4", "[::1]"])
    expect(isMachine(site), site).toBe(true);
  for (const site of ["example.com", "localhost.example.com", "1.example"])
    expect(isMachine(site), site).toBe(false);
  expect(initialOf(" élan")).toBe("É");
  expect(initialOf("")).toBe("");
});
