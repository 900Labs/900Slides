/**
 * Shape shortcuts apply only when the shape itself owns keyboard focus.
 * Descendant text/table editors must retain native typing, selection and IME.
 * @param {Pick<KeyboardEvent, 'key' | 'target' | 'currentTarget' | 'defaultPrevented' | 'isComposing' | 'altKey' | 'ctrlKey' | 'metaKey'>} event
 * @param {boolean} isTextBox
 * @returns {'select' | 'edit' | 'exit' | null}
 */
export function shapeKeyboardAction(event, isTextBox = false) {
  if (event.target !== event.currentTarget || event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey) return null
  if (event.key === 'Escape') return 'exit'
  if (event.key === 'Enter') return isTextBox ? 'edit' : 'select'
  if (event.key === ' ') return 'select'
  return null
}

/** Focus on a shape itself selects it; focus within a child editor does not.
 * @param {Pick<FocusEvent, 'target' | 'currentTarget'>} event
 * @param {boolean} readonly
 * @param {number} shapeIndex
 * @param {number | null} selectedShapeIndex
 */
export function shouldSelectShapeOnFocus(event, readonly, shapeIndex, selectedShapeIndex) {
  return !readonly && event.target === event.currentTarget && shapeIndex !== selectedShapeIndex
}

/** Ignore drops that would make a shape disappear entirely from the slide.
 * @param {import('./types').RectDto} frame
 * @param {import('./types').SlideSizeDto} [size]
 */
export function canDropShape(frame, size) {
  return frame.x + frame.width > 0 && frame.y + frame.height > 0 &&
    frame.x < (size?.widthEmu ?? 12_192_000) && frame.y < (size?.heightEmu ?? 6_858_000)
}
