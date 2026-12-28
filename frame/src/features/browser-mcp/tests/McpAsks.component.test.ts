import { beforeEach, describe, expect, test, vi } from "vitest";
import { page } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { BrowserMcpAsk } from "$shared/ipc/bindings";

const state = vi.hoisted(() => ({
  asks: [] as BrowserMcpAsk[],
  answer: vi.fn<(id: string, done: boolean) => Promise<boolean>>().mockResolvedValue(true),
  focusAskTab: vi.fn<(id: string) => Promise<boolean>>().mockResolvedValue(true),
}));

vi.mock("$domain/browser-mcp", () => ({
  browserMcp: {
    asks: () => state.asks,
    signingIn: () => null,
    answer: state.answer,
    focusAskTab: state.focusAskTab,
  },
}));

vi.mock("$domain/preferences", () => ({
  preferences: {
    value: () => "vertical",
  },
}));

vi.mock("$session/airspace.svelte", () => ({
  airspaceCut: () => ({ destroy() {} }),
}));

import McpAsks from "../components/McpAsks.svelte";

function makeAsk(partial: Partial<BrowserMcpAsk>): BrowserMcpAsk {
  return {
    id: "ask-1",
    kind: "user_action",
    client: "claude-code",
    site: "example.com",
    message: "",
    reason: null,
    has_tab: true,
    files: [],
    card_brand: null,
    card_last4: null,
    card_label: null,
    fill_cvv: false,
    sender_filter: null,
    ...partial,
  };
}

describe("McpAsks consent and handoff cards", () => {
  beforeEach(() => {
    state.asks = [];
    state.answer.mockClear();
    state.focusAskTab.mockClear();
  });

  test("renders Payment Blind-Fill card with origin, masked card, CVV flag, and invokes Allow once", async () => {
    state.asks = [
      makeAsk({
        id: "pay-1",
        kind: "payment_fill",
        site: "checkout.tokopedia.com",
        card_brand: "Visa",
        card_last4: "4242",
        card_label: "Personal",
        fill_cvv: true,
      }),
    ];
    render(McpAsks);
    await expect.element(page.getByText(/Visa •••• 4242/u)).toBeVisible();
    await expect.element(page.getByText(/https:\/\/checkout\.tokopedia\.com/u)).toBeVisible();
    await expect.element(page.getByText(/Includes stored security code \(CVV\)/u)).toBeVisible();
    await page.getByRole("button", { name: "Allow once" }).click();
    expect(state.answer).toHaveBeenCalledWith("pay-1", true);
  });

  test("renders File Upload card with filename, formatted size, folder, and invokes Upload", async () => {
    state.asks = [
      makeAsk({
        id: "up-1",
        kind: "upload",
        site: "instagram.com",
        files: [
          { name: "photo.jpg", folder: String.raw`C:\Users\demo\Pictures`, size_bytes: 2048 },
        ],
      }),
    ];
    render(McpAsks);
    await expect.element(page.getByText("photo.jpg")).toBeVisible();
    await expect.element(page.getByText("2.0 KB")).toBeVisible();
    await page.getByRole("button", { name: "Upload" }).click();
    expect(state.answer).toHaveBeenCalledWith("up-1", true);
  });

  test("renders Email OTP card with webmail host and sender filter", async () => {
    state.asks = [
      makeAsk({
        id: "otp-1",
        kind: "email_otp",
        site: "mail.google.com",
        sender_filter: "github",
      }),
    ];
    render(McpAsks);
    await expect.element(page.getByText(/mail\.google\.com/u)).toBeVisible();
    await expect.element(page.getByText(/Filter: github/u)).toBeVisible();
    await page.getByRole("button", { name: "Deny" }).click();
    expect(state.answer).toHaveBeenCalledWith("otp-1", false);
  });

  test("renders Human Handoff card with CAPTCHA badge, Focus tab, and Resume AI", async () => {
    state.asks = [
      makeAsk({
        id: "pause-1",
        kind: "pause_for_human",
        site: "x.com",
        reason: "captcha",
        message: "Complete Cloudflare Turnstile in this tab",
        has_tab: true,
      }),
    ];
    render(McpAsks);
    await expect.element(page.getByText("CAPTCHA")).toBeVisible();
    await expect.element(page.getByText("Complete Cloudflare Turnstile in this tab")).toBeVisible();
    await page.getByRole("button", { name: "Focus tab" }).click();
    expect(state.focusAskTab).toHaveBeenCalledWith("pause-1");
    await page.getByRole("button", { name: "Resume AI" }).click();
    expect(state.answer).toHaveBeenCalledWith("pause-1", true);
  });
});
