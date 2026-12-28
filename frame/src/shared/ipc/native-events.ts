import type {
  AccountChanged,
  AutofillPromptChanged,
  AutofillSuggestionsChanged,
  CloudSyncChanged,
  TranslateChanged,
  TranslateSelectionView,
  BrowserMcpChanged,
  ClipboardChanged,
  PrismJobChanged,
  PrismToolsChanged,
  PrismMediaDetected,
  PrismPickerRequested,
  PrismNotice,
  PanelState,
  ProfilesView,
  FaviconsView,
  NoteOpenRequested,
  NoteChanges,
  ResourceChanged,
  DownloadsChanged,
  BlockerStatusChanged,
  BrowserCredentialCapabilityChanged,
  FocusChanged,
  ExtensionActionFailed,
  ExtensionActionShortcut,
  ExtensionActionsChanged,
  FindResultView,
  ImportJobView,
  ItemsChanged,
  KeymapChanged,
  MiniView,
  PeekView,
  ScreenshotView,
  LayoutChanged,
  MediaPlayerChanged,
  OperationProcessed,
  PagePermissionPromptChanged,
  RuntimeStatusChanged,
  SearchChanged,
  TabChanged,
  UiCommand,
  SwipeScroll,
  WebExtensionAccessRequested,
  WebExtensionStoreClicked,
} from "./bindings";

type PayloadEvent<T> = { payload: T };
type Listener<T> = (event: PayloadEvent<T>) => void;
type PresentationTab = { tab: TabChanged; active: string | null };
type MiniPresentation = { tab: TabChanged };

function scopedEvent<T>(name: string) {
  return {
    listen(listener: Listener<T>): Promise<() => void> {
      const handler = (event: Event) => listener({ payload: (event as CustomEvent<T>).detail });
      window.addEventListener(name, handler);
      return Promise.resolve(() => window.removeEventListener(name, handler));
    },
  };
}

import type { LocalSendPeerView, LocalSendReceivedView, LocalSendStateView } from "./bindings";

export type UpdaterProgressPayload = {
  downloaded: number;
  total: number;
  percent: number;
};

export type LocalSendIncomingPayload = {
  offerId: string;
  senderAlias: string;
  senderModel: string | null;
  senderIp: string;
  files: { id: string; fileName: string; size: number; fileType: string }[];
  totalBytes: number;
  isTextOnly: boolean;
  textPreview: string | null;
};

export type LocalSendProgressPayload = {
  transferId: string;
  direction: string;
  peerAlias: string;
  fileName: string;
  fileIndex: number;
  fileCount: number;
  bytesTransferred: number;
  totalBytes: number;
  bytesPerSec: number;
  percent: number;
};

export type LocalSendPeerPayload = LocalSendPeerView;
export type LocalSendReceivedPayload = LocalSendReceivedView;
export type LocalSendStatusPayload = LocalSendStateView;

// Rust delivers these directly into the intended WebView. Do not replace this
// with @tauri-apps/api/event: its listen command accepts a caller-selected
// target, which would let the launcher panel subscribe to main-window state.
export const nativeEventNames = {
  windowsReputationManaged: "zephium:windows-reputation-managed",
  accountChanged: "zephium:account-changed",
  panelState: "zephium:panel-state",
  mini: "zephium:mini",
  miniPresentation: "zephium:mini-presentation",
  peek: "zephium:peek",
  screenshotTaken: "zephium:screenshot-taken",
  favicons: "zephium:favicons",
  noteOpenRequested: "zephium:note-open-requested",
  resourceChanged: "zephium:resource-changed",
  notesChanged: "zephium:notes-changed",
  downloadsChanged: "zephium:downloads-changed",
  resourceClose: "zephium:resource-close",
  resourceCloseCancelled: "zephium:resource-close-cancelled",
  browserCredentialCapabilityChanged: "zephium:browser-credential-capability",
  autofillPromptChanged: "zephium:autofill-prompt",
  autofillSuggestionsChanged: "zephium:autofill-suggestions",
  cloudSyncChanged: "zephium:cloud-sync",
  updaterProgress: "zephium:updater-progress",
  localSendPeers: "zephium:localsend-peers",
  localSendIncoming: "zephium:localsend-incoming",
  localSendProgress: "zephium:localsend-progress",
  localSendStatus: "zephium:localsend-status",
  localSendReceived: "zephium:localsend-received",
  translateChanged: "zephium:translate",
  translateSelection: "zephium:translate-selection",
  clipboardChanged: "zephium:clipboard-changed",
  browserMcpChanged: "zephium:browser-mcp-changed",
  prismJobChanged: "zephium:prism-job",
  prismToolsChanged: "zephium:prism-tools",
  prismMediaDetected: "zephium:prism-media",
  prismPickerRequested: "zephium:prism-picker",
  prismNotice: "zephium:prism-notice",
  itemsChanged: "zephium:items",
  tabChanged: "zephium:tab",
  extensionActionsChanged: "zephium:extension-actions",
  extensionActionFailed: "zephium:extension-action-failed",
  extensionActionShortcut: "zephium:extension-action-shortcut",
  pagePermissionPromptChanged: "zephium:page-permission-prompt",
  webExtensionAccessRequested: "zephium:web-extension-access",
  webExtensionStoreClicked: "zephium:web-extension-store-click",
  webExtensionDropped: "zephium:web-extension-dropped",
  browserReturn: "zephium:browser-return",
  presentationTab: "zephium:presentation-tab",
  uiCommand: "zephium:ui-command",
  keymapChanged: "zephium:keymap-changed",
  importProgress: "zephium:import-progress",
  find: "zephium:find",
  searchChanged: "zephium:search",
  layoutChanged: "zephium:layout",
  mediaPlayerChanged: "zephium:media-player",
  operationProcessed: "zephium:operation-processed",
  runtimeStatusChanged: "zephium:runtime-status",
  blockerStatusChanged: "zephium:blocker-status",
  focusChanged: "zephium:focus",
  swipeScroll: "zephium:swipe",
  profilesChanged: "zephium:profiles",
} as const;

export const events = {
  windowsReputationManaged: scopedEvent<boolean>(nativeEventNames.windowsReputationManaged),
  accountChanged: scopedEvent<AccountChanged>(nativeEventNames.accountChanged),
  favicons: scopedEvent<FaviconsView>(nativeEventNames.favicons),
  noteOpenRequested: scopedEvent<NoteOpenRequested>(nativeEventNames.noteOpenRequested),
  resourceClose: scopedEvent<string>(nativeEventNames.resourceClose),
  resourceCloseCancelled: scopedEvent<string>(nativeEventNames.resourceCloseCancelled),
  resourceChanged: scopedEvent<ResourceChanged>(nativeEventNames.resourceChanged),
  notesChanged: scopedEvent<NoteChanges>(nativeEventNames.notesChanged),
  downloadsChanged: scopedEvent<DownloadsChanged>(nativeEventNames.downloadsChanged),
  panelState: scopedEvent<PanelState>(nativeEventNames.panelState),
  mini: scopedEvent<MiniView>(nativeEventNames.mini),
  miniPresentation: scopedEvent<MiniPresentation>(nativeEventNames.miniPresentation),
  peek: scopedEvent<PeekView | null>(nativeEventNames.peek),
  screenshotTaken: scopedEvent<ScreenshotView>(nativeEventNames.screenshotTaken),
  browserCredentialCapabilityChanged: scopedEvent<BrowserCredentialCapabilityChanged>(
    nativeEventNames.browserCredentialCapabilityChanged,
  ),
  autofillPromptChanged: scopedEvent<AutofillPromptChanged>(nativeEventNames.autofillPromptChanged),
  clipboardChanged: scopedEvent<ClipboardChanged>(nativeEventNames.clipboardChanged),
  browserMcpChanged: scopedEvent<BrowserMcpChanged>(nativeEventNames.browserMcpChanged),
  prismJobChanged: scopedEvent<PrismJobChanged>(nativeEventNames.prismJobChanged),
  prismToolsChanged: scopedEvent<PrismToolsChanged>(nativeEventNames.prismToolsChanged),
  prismMediaDetected: scopedEvent<PrismMediaDetected>(nativeEventNames.prismMediaDetected),
  prismPickerRequested: scopedEvent<PrismPickerRequested>(nativeEventNames.prismPickerRequested),
  prismNotice: scopedEvent<PrismNotice>(nativeEventNames.prismNotice),
  cloudSyncChanged: scopedEvent<CloudSyncChanged>(nativeEventNames.cloudSyncChanged),
  updaterProgress: scopedEvent<UpdaterProgressPayload>(nativeEventNames.updaterProgress),
  localSendPeers: scopedEvent<LocalSendPeerPayload[]>(nativeEventNames.localSendPeers),
  localSendIncoming: scopedEvent<LocalSendIncomingPayload>(nativeEventNames.localSendIncoming),
  localSendProgress: scopedEvent<LocalSendProgressPayload>(nativeEventNames.localSendProgress),
  localSendStatus: scopedEvent<LocalSendStatusPayload>(nativeEventNames.localSendStatus),
  localSendReceived: scopedEvent<LocalSendReceivedPayload>(nativeEventNames.localSendReceived),
  autofillSuggestionsChanged: scopedEvent<AutofillSuggestionsChanged>(
    nativeEventNames.autofillSuggestionsChanged,
  ),
  translateChanged: scopedEvent<TranslateChanged>(nativeEventNames.translateChanged),
  translateSelection: scopedEvent<TranslateSelectionView | null>(
    nativeEventNames.translateSelection,
  ),
  itemsChanged: scopedEvent<ItemsChanged>(nativeEventNames.itemsChanged),
  tabChanged: scopedEvent<TabChanged>(nativeEventNames.tabChanged),
  extensionActionsChanged: scopedEvent<ExtensionActionsChanged>(
    nativeEventNames.extensionActionsChanged,
  ),
  extensionActionFailed: scopedEvent<ExtensionActionFailed>(nativeEventNames.extensionActionFailed),
  extensionActionShortcut: scopedEvent<ExtensionActionShortcut>(
    nativeEventNames.extensionActionShortcut,
  ),
  pagePermissionPromptChanged: scopedEvent<PagePermissionPromptChanged>(
    nativeEventNames.pagePermissionPromptChanged,
  ),
  webExtensionAccessRequested: scopedEvent<WebExtensionAccessRequested>(
    nativeEventNames.webExtensionAccessRequested,
  ),
  webExtensionStoreClicked: scopedEvent<WebExtensionStoreClicked>(
    nativeEventNames.webExtensionStoreClicked,
  ),
  /** The path of an extension package dropped on the browser. */
  webExtensionDropped: scopedEvent<string>(nativeEventNames.webExtensionDropped),
  browserReturn: scopedEvent<ItemsChanged>(nativeEventNames.browserReturn),
  presentationTab: scopedEvent<PresentationTab>(nativeEventNames.presentationTab),
  uiCommand: scopedEvent<UiCommand>(nativeEventNames.uiCommand),
  keymapChanged: scopedEvent<KeymapChanged>(nativeEventNames.keymapChanged),
  importProgress: scopedEvent<ImportJobView>(nativeEventNames.importProgress),
  find: scopedEvent<FindResultView>(nativeEventNames.find),
  searchChanged: scopedEvent<SearchChanged>(nativeEventNames.searchChanged),
  layoutChanged: scopedEvent<LayoutChanged>(nativeEventNames.layoutChanged),
  mediaPlayerChanged: scopedEvent<MediaPlayerChanged>(nativeEventNames.mediaPlayerChanged),
  operationProcessed: scopedEvent<OperationProcessed>(nativeEventNames.operationProcessed),
  runtimeStatusChanged: scopedEvent<RuntimeStatusChanged>(nativeEventNames.runtimeStatusChanged),
  blockerStatusChanged: scopedEvent<BlockerStatusChanged>(nativeEventNames.blockerStatusChanged),
  focusChanged: scopedEvent<FocusChanged>(nativeEventNames.focusChanged),
  swipeScroll: scopedEvent<SwipeScroll>(nativeEventNames.swipeScroll),
  profilesChanged: scopedEvent<ProfilesView>(nativeEventNames.profilesChanged),
};
