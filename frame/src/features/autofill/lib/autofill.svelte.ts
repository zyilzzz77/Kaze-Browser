import * as m from "$shared/i18n/messages";
import {
  commands,
  type AutofillListHold,
  type AutofillPickOutcome,
  type AutofillPromptAcceptInput,
  type AutofillPromptView,
  type AutofillRectView,
  type AutofillSuggestionsView,
} from "$shared/ipc/bindings";
import { events } from "$shared/ipc/native-events";
import * as notices from "$session/notice.svelte";

let currentPrompt = $state<AutofillPromptView | null>(null);
let currentIndicator = $state<string | null>(null);
let currentSuggestions = $state<AutofillSuggestionsView | null>(null);
let currentNotice = $state<{ message: string; rect: AutofillRectView } | null>(null);
let stops: Array<() => void> = [];
let picking = false;
/** What the person is doing with the open list, as native was last told. */
let held: AutofillListHold = "released";
let noticeTimer: ReturnType<typeof setTimeout> | null = null;

const NOTICE_MS = 4000;

function noticeFor(outcome: Exclude<AutofillPickOutcome, "filled" | "too_soon">): string {
  if (outcome === "stale") return m.autofill_pick_stale();
  if (outcome === "rejected") return m.autofill_pick_rejected();
  return m.autofill_pick_failed();
}

function setNotice(message: string | null, rect: AutofillRectView) {
  if (noticeTimer) clearTimeout(noticeTimer);
  noticeTimer = null;
  currentNotice = message ? { message, rect } : null;
  if (message) {
    noticeTimer = setTimeout(() => {
      currentNotice = null;
      noticeTimer = null;
    }, NOTICE_MS);
  }
}

export const autofill = {
  prompt: () => currentPrompt,
  indicator: () => currentIndicator,
  suggestions: () => currentSuggestions,
  notice: () => currentNotice,

  init() {
    this.dispose();
    let active = true;
    void events.autofillPromptChanged
      .listen(({ payload }) => {
        currentPrompt = payload.prompt;
        currentIndicator = payload.indicator;
        if (payload.saved_for)
          notices.show(m.autofill_saved_for({ host: payload.saved_for }), "data");
      })
      .then((unlisten) => {
        if (active) stops.push(unlisten);
        else unlisten();
      });
    void events.autofillSuggestionsChanged
      .listen(({ payload }) => {
        currentSuggestions = payload.suggestions;
        held = "released";
        if (payload.suggestions) currentNotice = null;
      })
      .then((unlisten) => {
        if (active) stops.push(unlisten);
        else unlisten();
      });
    return () => {
      active = false;
      this.dispose();
    };
  },

  dispose() {
    for (const stop of stops) stop();
    stops = [];
  },

  async acceptPrompt(answer: AutofillPromptAcceptInput) {
    const ok = await commands.autofillPromptAccept(answer);
    if (ok) {
      currentPrompt = null;
      currentIndicator = null;
    }
    return ok;
  },

  async dismissPrompt() {
    currentPrompt = null;
    await commands.autofillPromptDismiss();
  },

  async reopenPrompt() {
    await commands.autofillPromptReopen();
  },

  async neverForSite() {
    currentPrompt = null;
    currentIndicator = null;
    await commands.autofillPromptNever();
  },

  /**
   * Fills the focused field from `itemId`. The list stays on screen until the
   * native side reports the real outcome: a transient failure keeps it (with a
   * notice) so the pick can be retried; only a settled fill or a stale page
   * closes it.
   */
  async pickSuggestion(itemId: string): Promise<AutofillPickOutcome | null> {
    const current = currentSuggestions;
    if (!current || picking) return null;
    picking = true;
    let outcome: AutofillPickOutcome;
    try {
      outcome = await commands.autofillSuggestionPick(itemId, current.generation);
    } catch {
      outcome = "failed";
    } finally {
      picking = false;
    }
    // The list had only just come up: the press may have been for the page.
    if (outcome === "too_soon") return outcome;
    if (outcome === "filled") {
      if (currentSuggestions?.generation === current.generation) currentSuggestions = null;
      setNotice(null, current.rect);
    } else if (outcome === "stale") {
      if (currentSuggestions?.generation === current.generation) currentSuggestions = null;
      setNotice(noticeFor(outcome), current.rect);
    } else {
      setNotice(noticeFor(outcome), current.rect);
    }
    return outcome;
  },

  /** Whether the arrow keys walk the list, which has the keyboard then. */
  walked: () => held === "keyboard",

  /**
   * Says that the person is using the list, which would else go soon after its
   * page lost the focus: pressing the scrollbar alone takes it. The pointer
   * passing over a list walked by key changes nothing.
   */
  async holdSuggestions(hold: AutofillListHold) {
    if (!currentSuggestions || held === hold || (held === "keyboard" && hold !== "keyboard"))
      return;
    held = hold;
    await commands.autofillSuggestionsHold(currentSuggestions.generation, hold);
  },

  /** `backToPage` gives the keyboard back to the field the list stood by. */
  async dismissSuggestions(backToPage = false) {
    if (!currentSuggestions) return;
    currentSuggestions = null;
    held = "released";
    setNotice(null, { x: null, y: null, width: null, height: null });
    await commands.autofillSuggestionsDismiss(backToPage);
  },
};
