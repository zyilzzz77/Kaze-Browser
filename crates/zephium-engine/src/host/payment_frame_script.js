// Runs once, in a payment company's own frame, when the person has just used
// the page: to see which field they are in, to fill the card they chose, or to
// read the one they sent. It leaves nothing behind in the frame.
(function (op, card, origin) {
  "use strict";
  // No page can say it is elsewhere than it is. One that has taken the place
  // of the company's gets no further than this.
  if (location.origin !== origin) return "none";
  /*__ZEPHIUM_FIELD_TOOLS__*/
  const controls = inputsIn(document.documentElement);
  if (op === "fill") return fillCard(controls, card, false) ? "filled" : "none";
  if (op === "read") return JSON.stringify(readCard(controls));
  const fields = controls.filter((el) => isVisibleInput(el) && ofCard(cardRole(el)));
  const active = fields.find((el) => el === document.activeElement);
  return JSON.stringify({
    here: document.hasFocus() && fields.length > 0,
    rect: active ? rectOf(active) : null,
  });
})
