export { autofill } from "./lib/autofill.svelte";
export const loadAutofillSavePopover = () => import("./components/AutofillSavePopover.svelte");
export const loadAutofillSuggestions = () =>
  import("./components/AutofillSuggestionDropdown.svelte");
export { default as AutofillIndicatorButton } from "./components/AutofillIndicatorButton.svelte";
