/** What the toolbar's download button shows. The list behind it finds out, and
 *  is loaded after the window's first paint; until then there is nothing. */
type DownloadActivity = {
  /** How many files are on their way. */
  count: number;
  /** All of them together, where every size is known. */
  percent: number | null;
  /** None of them moves: each waits, or was paused. */
  still: boolean;
  /** Everything has just arrived. */
  done: boolean;
  /** One failed, or asks to be kept, and the list was not opened since. */
  attention: boolean;
};

const QUIET: DownloadActivity = {
  count: 0,
  percent: null,
  still: false,
  done: false,
  attention: false,
};

/** The recent downloads, opened by the button in the toolbar of either layout. */
class DownloadsMenu {
  open = $state(false);
  anchor = $state.raw<HTMLElement | null>(null);
  activity = $state.raw<DownloadActivity>(QUIET);

  toggle(button: HTMLElement) {
    if (this.open) return this.close();
    this.anchor = button;
    this.open = true;
  }

  close() {
    this.open = false;
    this.anchor = null;
  }

  report(next: DownloadActivity | null) {
    this.activity = next ?? QUIET;
  }
}

export const downloadsMenu = new DownloadsMenu();
