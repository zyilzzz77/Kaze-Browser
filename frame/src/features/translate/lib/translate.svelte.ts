import { commands, type TranslateChanged, type TranslateSelectionView } from "$shared/ipc/bindings";
import { events } from "$shared/ipc/native-events";
import { SvelteMap } from "svelte/reactivity";

/** What native last said of each tab, and of the selection asked about. It
 *  decides all of it: a command it takes is only told of here as it goes. */
const pages = new SvelteMap<string, TranslateChanged>();
let selection = $state.raw<TranslateSelectionView | null>(null);

export const translate = {
  page: (tab: string | undefined) => (tab === undefined ? undefined : pages.get(tab)),
  selection: () => selection,

  init() {
    let active = true;
    const stops: Array<() => void> = [];
    const keep = (unlisten: () => void) => {
      if (active) stops.push(unlisten);
      else unlisten();
    };
    void events.translateChanged
      .listen(({ payload }) => {
        if (payload.state === "gone") pages.delete(payload.tab);
        else pages.set(payload.tab, payload);
      })
      .then(keep);
    void events.translateSelection.listen(({ payload }) => (selection = payload)).then(keep);
    return () => {
      active = false;
      for (const stop of stops) stop();
      pages.clear();
      selection = null;
    };
  },

  /** Each answers whether native took it. */
  start: (tab: string, target: string | null = null) =>
    commands.translatePage(tab, target).catch(() => false),
  show: (tab: string, translated: boolean) =>
    commands.translateShow(tab, translated).catch(() => false),
  retarget: (request: number, target: string) =>
    commands.translateSelection(request, target).catch(() => false),

  dismissSelection() {
    const request = selection?.request;
    selection = null;
    if (request !== undefined) void commands.translateSelection(request, null).catch(() => false);
  },
};
