/** The panel under the address bar's button, in either layout. */
class TranslateMenu {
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

export const translateMenu = new TranslateMenu();
