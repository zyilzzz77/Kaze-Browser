import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the frame's card and page begin where native cuts them, by one token", () => {
  const layout = read("../../../../../crates/zephium-core/src/layout.rs");
  const native = /pub const HIDDEN_PAGE_GUTTER: f64 = ([\d.]+);/u.exec(layout)?.[1];
  expect(layout).toContain("pub const HIDDEN_CARD_INLINE_START: f64 = HIDDEN_PAGE_GUTTER;");
  const token = /--hidden-page-gutter: ([\d.]+)px;/u.exec(read("../../../styles/tokens.css"))?.[1];
  expect(Number(token)).toBe(Number(native));

  const card = /\.browser-sidebar\[data-hidden\] \{[^}]*\}/u.exec(
    read("../components/Sidebar.svelte"),
  )?.[0];
  expect(card).toContain("inset-inline-start: var(--hidden-page-gutter);");
  expect(card).toContain("inset-block: 8px;");
  expect(card).toContain("padding-inline: 8px;");
  expect(read("../../../styles/browser.css")).toContain(
    "padding-inline-start: var(--hidden-page-gutter);",
  );
});
