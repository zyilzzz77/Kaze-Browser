import { expect, test } from "vitest";
import { isLocal, siteOf } from "../lib/mcp-sites";

test("a site is the host of what was typed", () => {
  expect(siteOf(" Staging.Example.com ")).toBe("staging.example.com");
  expect(siteOf("https://staging.example.com:8443/a?b=c")).toBe("staging.example.com");
  expect(siteOf("staging.example.com:3000")).toBe("staging.example.com");
  expect(siteOf("bücher.example")).toBe("xn--bcher-kva.example");
  expect(siteOf("192.168.1.5")).toBe("192.168.1.5");
});

test("what is no single site is refused", () => {
  for (const typed of ["", "*", "*.example.com", "two words", "me@example.com", "https://"])
    expect(siteOf(typed), typed).toBeNull();
});

test("this computer needs no entry", () => {
  expect(isLocal(siteOf("http://localhost:5173")!)).toBe(true);
  expect(isLocal("example.com")).toBe(false);
});
