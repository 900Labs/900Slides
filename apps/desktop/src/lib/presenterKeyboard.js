/**
 * Keep presentation shortcuts out of native controls and assistive shortcuts.
 * @param {KeyboardEvent} event
 */
export function shouldHandlePresenterKey(event) {
  if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey) return false
  const target = event.target
  if (target instanceof Element &&
      target.closest('button, input, select, textarea, a[href], [contenteditable]:not([contenteditable="false"]), [role="button"], [role="slider"], [role="textbox"]')) return false
  return true
}
