/** The list of connected agents, opened by the button in either layout. */
class McpMenu {
  open = $state(false);
  anchor = $state.raw<HTMLElement | null>(null);

  toggle(button: HTMLElement) {
    if (this.open) return this.close();
    this.anchor = button;
    this.open = true;
  }

  close() {
    this.open = false;
    this.anchor = null;
  }
}

export const mcpMenu = new McpMenu();
