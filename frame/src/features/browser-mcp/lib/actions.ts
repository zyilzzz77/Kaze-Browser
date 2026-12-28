import * as m from "$shared/i18n/messages";
import type { BrowserMcpAction, BrowserMcpClient } from "$shared/ipc/bindings";

const DID: Record<string, () => string> = {
  browser_list_tabs: m.mcp_did_list_tabs,
  browser_new_tab: m.mcp_did_new_tab,
  browser_switch_tab: m.mcp_did_switch_tab,
  browser_close_tab: m.mcp_did_close_tab,
  browser_search: m.mcp_did_search,
  browser_read_pages: m.mcp_did_read_pages,
  browser_navigate: m.mcp_did_navigate,
  browser_history: m.mcp_did_history,
  browser_wait: m.mcp_did_wait,
  browser_snapshot: m.mcp_did_read,
  browser_get_text: m.mcp_did_read,
  browser_screenshot: m.mcp_did_screenshot,
  browser_console_logs: m.mcp_did_console,
  browser_click: m.mcp_did_click,
  browser_type: m.mcp_did_type,
  browser_press_key: m.mcp_did_press_key,
  browser_select_option: m.mcp_did_select,
  browser_hover: m.mcp_did_hover,
  browser_scroll: m.mcp_did_scroll,
  browser_drag: m.mcp_did_drag,
  browser_upload_file: m.mcp_did_upload,
  browser_handle_dialog: m.mcp_did_dialog,
  browser_media: m.mcp_did_media,
  browser_save_pdf: m.mcp_did_pdf,
  browser_network: m.mcp_did_network,
  browser_evaluate: m.mcp_did_evaluate,
  browser_request_user_action: m.mcp_did_ask,
  web_fetch: m.mcp_did_fetch,
  browser_input_rich: m.mcp_did_input_rich,
  browser_maps_research: m.mcp_did_maps,
  browser_pause_for_human: m.mcp_did_pause,
  browser_list_payment_cards: m.mcp_did_list_cards,
  browser_fill_payment_card: m.mcp_did_fill_card,
  browser_check_email_otp: m.mcp_did_email_otp,
};

/** What a tool did, in plain words; one this frame does not know keeps its name. */
export const deed = (tool: string): string => (Object.hasOwn(DID, tool) ? DID[tool]!() : tool);

/** How it ended, where that is not simply done. */
export function ending(outcome: BrowserMcpAction["outcome"]): string | null {
  switch (outcome) {
    case "running":
      return m.mcp_outcome_running();
    case "refused":
      return m.mcp_outcome_refused();
    case "cancelled":
      return m.mcp_outcome_cancelled();
    case "done":
      return null;
  }
}

/** The connected agents by name; more than two are only counted. */
export function agentNames(clients: readonly BrowserMcpClient[]): string {
  const names = [...new Set(clients.map((client) => client.name))];
  return names.length > 2 ? m.mcp_button_many({ count: names.length }) : names.join(", ");
}
