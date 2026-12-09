/** Clean «open file» arrow: a diagonal line with an L-shaped arrowhead.
 * No surrounding square — at 16px a box reads as a crossed-out square. */
export function ExternalLinkIcon() {
  return (
    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" opacity="0.72">
      <path d="M7 17L17 7" />
      <path d="M8 7h9v9" />
    </svg>
  );
}
