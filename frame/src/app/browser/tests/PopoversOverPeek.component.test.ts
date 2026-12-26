import "$styles/global.css";
import { afterAll, afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type {
  AutofillPromptView,
  BrowserMcpStatus,
  PeekView,
  TranslateSelectionView,
} from "$shared/ipc/bindings";
import { mcpStatus } from "$shared/testing/browser-mcp";
import { revision, spaceFixture, tabFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";

// A page in a link preview, as a sign-in window is, asks for the same things
// as any other. What answers it must lie over the preview's card: the page is
// cut open there, and under the card there is only the card to be seen.

const native = vi.hoisted(() => ({
  status: null as unknown,
  answers: {} as Record<string, unknown>,
  act: vi.fn(),
}));
vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("$shared/ipc/bindings", () => ({
  commands: new Proxy(
    {},
    {
      get: (_, name) =>
        typeof name === "symbol" || name === "then"
          ? undefined
          : name === "peekAction"
            ? native.act
            : async (key: string) =>
                name === "browserMcpStatus"
                  ? native.status
                  : name === "settingGet"
                    ? key === "clipboard.enabled" || key === "mcp.enabled"
                      ? "true"
                      : null
                    : (native.answers[name] ?? null),
    },
  ),
}));

import { browserMcp } from "$domain/browser-mcp";
import { preferences } from "$domain/preferences";
import { tabs } from "$domain/tabs";
import { autofill, loadAutofillSavePopover, loadAutofillSuggestions } from "$features/autofill";
import { loadMcpAsks } from "$features/browser-mcp";
import { clipboardPanel, loadClipboardPanel } from "$features/clipboard";
import { loadPrismChrome } from "$features/downloads";
import { loadLinkPeek } from "$features/mini";
import { loadSelectionPanel, translate } from "$features/translate";

const AREA = { x: 0, y: 0, width: 1280, height: 800 };
const preview: PeekView = {
  mini: { window: 7, tab: tabFixture(), spaces: [], space: null, pinned: false },
  expanded: true,
  layout: {
    area: AREA,
    card: AREA,
    page: { x: 0, y: 44, width: 1280, height: 756 },
    floating: { x: 172, y: 58, width: 656, height: 504 },
  },
};

const login: AutofillPromptView = {
  kind: "save_password",
  origin: "https://accounts.example",
  host: "accounts.example",
  visible: true,
  username: "me@example.test",
  password_length: 9,
  card_brand: "",
  card_last4: "",
  cardholder_name: "",
  exp_month: 0,
  exp_year: 0,
  nickname: "",
  card_kind: "credit",
  has_code: false,
};
const prompt = (more: Partial<AutofillPromptView> = {}) =>
  emitNativeEvent("autofillPromptChanged", {
    prompt: { ...login, ...more },
    indicator: null,
    saved_for: null,
  });
const selected: TranslateSelectionView = {
  request: 3,
  tab: "elsewhere",
  rect: { x: 300, y: 300, width: 80, height: 20 },
  text: "Bonjour",
  translated: "Hello",
  source: "fr",
  target: "en",
  service: "google",
  reason: null,
};

let stops: Array<() => void> = [];
beforeAll(() => {
  document.documentElement.dataset.reduceMotion = "true";
});
afterAll(() => {
  delete document.documentElement.dataset.reduceMotion;
});
beforeEach(async () => {
  native.status = mcpStatus();
  native.answers = { airspaceCuts: true, clipboardList: { items: [] }, clipboardPanel: true };
  native.act.mockResolvedValue({ accepted: true, operation_id: null });
  await page.viewport(1280, 800);
  await preferences.init();
  stops = [autofill.init(), translate.init()];
});
afterEach(() => {
  emitNativeEvent("peek", null);
  clipboardPanel.dismiss(false);
  for (const stop of stops) stop();
  browserMcp.dispose();
  preferences.dispose();
  tabs.dispose();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

/** Each thing that may lie over a page: how it is asked for, and whether the
 *  keyboard's Escape takes it away. */
const popovers: Record<string, { key: string; stays?: true; show: () => Promise<void> }> = {
  "the saved logins": {
    key: "autofill-suggest",
    async show() {
      await render((await loadAutofillSuggestions()).default, { onmanage: () => {} });
      emitNativeEvent("autofillSuggestionsChanged", {
        suggestions: {
          generation: 1,
          rect: { x: 500, y: 300, width: 320, height: 36 },
          items: [
            {
              id: "1",
              kind: "password",
              primary: "me@example.test",
              secondary: "accounts.example",
              elsewhere: false,
              badges: [],
            },
          ],
        },
      });
    },
  },
  "the offer to save a login": {
    key: "autofill-save",
    async show() {
      await render((await loadAutofillSavePopover()).default);
      prompt();
    },
  },
  "the offer to save a virtual card": {
    key: "autofill-save",
    async show() {
      await render((await loadAutofillSavePopover()).default);
      prompt({ kind: "save_card", card_brand: "Visa", card_last4: "4242", card_kind: "virtual" });
    },
  },
  "a translated selection": {
    key: "translate-selection",
    async show() {
      const { default: Panel } = await loadSelectionPanel();
      await tabs.init();
      const tab = tabFixture({ id: selected.tab });
      emitNativeEvent("itemsChanged", {
        projection_revision: revision(900),
        profile: { id: "profile", name: "Personal", kind: "default" },
        spaces: [spaceFixture("space", "Space")],
        active_space_id: "space",
        nodes: [],
        tabs: [tab],
        active: tab.id,
        split_group: null,
      });
      emitNativeEvent("translateSelection", selected);
      const screen = await render(Panel, { selection: selected });
      // As the shell does: gone once there is no selection to show.
      const dismiss = translate.dismissSelection;
      vi.spyOn(translate, "dismissSelection").mockImplementation(() => {
        dismiss.call(translate);
        void screen.unmount();
      });
    },
  },
  "the quality of a download": {
    key: "prism-picker",
    async show() {
      await render((await loadPrismChrome()).default, { onopen: () => {} });
      emitNativeEvent("prismPickerRequested", {
        tab_id: "tab",
        media: {
          url: "https://video.example/watch",
          title: "A video",
          site: null,
        } as never,
        lookup: null,
      });
    },
  },
  "the clipboard": {
    key: "clipboard-panel",
    async show() {
      await render((await loadClipboardPanel()).default);
      clipboardPanel.show();
    },
  },
  "an agent's request": {
    key: "mcp-asks",
    // It takes an answer; no key gives one by accident.
    stays: true,
    async show() {
      native.status = mcpStatus({
        asks: [
          { id: "ask", client: "claude-code", site: "a.example", reason: "Sign in", files: [] },
        ] as unknown as BrowserMcpStatus["asks"],
      });
      await browserMcp.init();
      browserMcp.follow(true);
      await render((await loadMcpAsks()).default);
    },
  },
};

const lying = (key: string) => document.querySelector<HTMLElement>(`[data-airspace-key="${key}"]`);
const peekPhase = () => document.querySelector<HTMLElement>(".peek")?.dataset.phase;

test.each(Object.entries(popovers))(
  "%s lies over a link preview and answers Escape before it",
  async (_, { key, stays, show }) => {
    await render((await loadLinkPeek()).default, { onfail: () => {} });
    emitNativeEvent("peek", preview);
    await expect.poll(peekPhase).toBe("open");
    await show();
    await expect.poll(() => lying(key)).not.toBeNull();
    const popover = lying(key)!;
    await expect.poll(() => popover.getBoundingClientRect().height).toBeGreaterThan(20);

    const { left, top, width, height } = popover.getBoundingClientRect();
    for (const [x, y] of [
      [0.5, 0.5],
      [0.1, 0.5],
      [0.9, 0.5],
      [0.5, 0.1],
      [0.5, 0.9],
    ] as const) {
      const hit = document.elementFromPoint(left + width * x, top + height * y);
      expect(popover.contains(hit), `${x} ${y}: ${hit?.className}`).toBe(true);
    }

    await userEvent.keyboard("{Escape}");
    expect(native.act).not.toHaveBeenCalled();
    if (stays) return expect(lying(key)).not.toBeNull();
    await expect.poll(() => lying(key)).toBeNull();
    await userEvent.keyboard("{Escape}");
    expect(native.act).toHaveBeenCalledExactlyOnceWith("close");
  },
);

test("a passing word about a field does not hold Escape back", async () => {
  await render((await loadLinkPeek()).default, { onfail: () => {} });
  emitNativeEvent("peek", preview);
  await expect.poll(peekPhase).toBe("open");
  const word = document.createElement("div");
  word.className = "autofill-notice";
  word.dataset.airspaceKey = "autofill-suggest";
  document.body.append(word);
  await userEvent.keyboard("{Escape}");
  word.remove();
  expect(native.act).toHaveBeenCalledExactlyOnceWith("close");
});
