/** What a stranger calls itself, kept from reordering the sentence around it:
 *  between the marks for "first strong isolate" and "pop directional isolate". */
export const isolated = (text: string): string =>
  `${String.fromCodePoint(0x2068)}${text}${String.fromCodePoint(0x2069)}`;
