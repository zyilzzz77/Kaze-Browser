/** The KAZE wordmark's letters as one clean geometric path, in the coordinates
 *  of `public/zephium-wordmark.svg`, so the Start Page and Onboarding particle
 *  animation can render and sample it from a single vector definition. */
export const WORDMARK = {
  /** The file's view box. */
  x: 0,
  y: 0,
  width: 358,
  height: 84,
  /** The scale the file draws its letters at. */
  scaleX: 1,
  scaleY: 1,
  d: "M10 8H22V76H10ZM22 42L58 8H74L39 41L76 76H59L22 42ZM127 8H139L170 76H157L149 58H117L109 76H96L127 8ZM133 22L122 47H144ZM194 8H258V19L211 65H258V76H192V65L239 19H194ZM282 8H346V19H294V36H338V47H294V65H348V76H282Z",
} as const;
