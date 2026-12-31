import { sameRunFormatting } from './preserveTextRuns.js'

/** @typedef {import('./types').ParagraphDto} Paragraph */
/** @typedef {import('./types').ParagraphStyleDto} ParagraphStyle */
/** @typedef {import('./types').RunDto} Run */
/** @typedef {import('./types').ColorDto} Color */
/** @typedef {{start: number, end: number}} TextRange */
/** @typedef {TextRange & {text: string}} TextReplacement */
/** @typedef {'bold' | 'italic' | 'underline' | 'strikethrough' | 'code' | 'superscript' | 'subscript'} RunFormat */
/** @typedef {Partial<Pick<Run, 'fontFamily' | 'fontSize' | 'color'>>} RunStylePatch */
/** @typedef {RunStylePatch & Partial<Pick<Run, 'bold' | 'italic' | 'underline' | 'strikethrough' | 'code' | 'verticalAlign'>>} TypingFormat */
/** @typedef {Partial<Pick<ParagraphStyle, 'alignment' | 'indentLevel' | 'heading' | 'blockquote' | 'codeBlock' | 'codeStepRanges' | 'lineSpacing' | 'spaceBefore' | 'spaceAfter' | 'defaultTabSize' | 'tabStops'> & Pick<Paragraph, 'listStyle'>> & {indentDelta?: -1 | 1}} ParagraphStylePatch */

/** @type {RunFormat[]} */
const formats = ['bold', 'italic', 'underline', 'strikethrough', 'code', 'superscript', 'subscript']

/** @type {Run} */
const defaultRun = {
  text: '', bold: false, italic: false, underline: false, strikethrough: false,
  verticalAlign: 'baseline', code: false,
}

/** @type {Paragraph} */
const defaultParagraph = {
  runs: [],
  listStyle: 'none',
  style: { blockquote: false, codeBlock: false, indentLevel: 0 },
}

/** @param {Paragraph} paragraph */
function paragraphText(paragraph) {
  return paragraph.runs.map((run) => run.text).join('')
}

/** @param {Paragraph[]} paragraphs */
export function textFromParagraphs(paragraphs) {
  return paragraphs.map(paragraphText).join('\n')
}

/**
 * Builds editable paragraphs for older table cells with only a plain value.
 * @param {import('./types').TableCellDto} cell
 * @param {boolean} isHeader
 * @returns {Paragraph[]}
 */
export function tableCellParagraphs(cell, isHeader) {
  return cell.richText?.length ? cell.richText : cell.text.split(/\r\n?|\n/).map((text) => ({
    ...defaultParagraph,
    style: { ...defaultParagraph.style, alignment: cell.align },
    runs: [{ ...defaultRun, text, bold: isHeader }],
  }))
}

/**
 * A history snapshot may remove the table or shift its rows and columns. Keep
 * a cell selection only when the table and grid still match at that address.
 * @param {import('./types').SlideSnapshot | null | undefined} before
 * @param {import('./types').SlideSnapshot | null | undefined} after
 * @param {{shapeIndex: number, row: number, col: number}} address
 */
export function canRetainTableCell(before, after, { shapeIndex, row, col }) {
  if (!before || !after || before.id !== after.id) return false
  const previousShape = before.shapes[shapeIndex]
  const nextShape = after.shapes[shapeIndex]
  if (previousShape?.kind !== 'table' || nextShape?.kind !== 'table') return false
  const previous = /** @type {import('./types').TableShapeSnapshot} */ (previousShape.value)
  const next = /** @type {import('./types').TableShapeSnapshot} */ (nextShape.value)
  const sameGrid = previous.columnWidths.length === next.columnWidths.length &&
    previous.rows.length === next.rows.length &&
    previous.rows.every(({ cells }, index) => cells.length === next.rows[index].cells.length)
  if (!sameGrid || !previous.rows[row]?.cells[col] || !next.rows[row]?.cells[col]) return false
  if (previous.id || next.id) return previous.id === next.id

  // Older documents and newly added tables may have no shape ID. The
  // unchanged shape slot and grid geometry identify ordinary cell edits.
  return before.shapes.length === after.shapes.length &&
    JSON.stringify(previous.transform) === JSON.stringify(next.transform) &&
    previous.columnWidths.every((width, index) => width === next.columnWidths[index]) &&
    previous.rows.every(({ height }, index) => height === next.rows[index].height)
}

/** Resolves a textarea's UTF-16 offset. A newline follows its preceding paragraph.
 * @param {Paragraph[]} paragraphs
 * @param {number} offset
 */
function locateOffset(paragraphs, offset) {
  for (let index = 0; index < paragraphs.length; index += 1) {
    const text = paragraphText(paragraphs[index])
    if (offset <= text.length || index === paragraphs.length - 1) {
      return { index, offset: Math.min(offset, text.length), length: text.length }
    }
    offset -= text.length + 1
  }
  return { index: 0, offset: 0, length: 0 }
}

/**
 * Inherit the run on the left at a caret, or the first selected run when replacing
 * text. At a paragraph's start, use its first run or its blank typing run.
 * @param {Paragraph[]} paragraphs
 * @param {TextRange} range
 */
function inheritedRun(paragraphs, range) {
  const { index, offset } = locateOffset(paragraphs, range.start)
  const runs = paragraphs[index]?.runs ?? []
  let position = offset
  for (const run of runs) {
    if (run.text.length === 0) continue
    if (position < run.text.length || (range.start === range.end && position === run.text.length)) return run
    position -= run.text.length
  }
  return runs.at(-1) ?? defaultRun
}

/** @param {Run} run @param {RunFormat} format */
function hasFormat(run, format) {
  if (format === 'superscript' || format === 'subscript') return run.verticalAlign === format
  return run[format]
}

/** @param {RunFormat} format @param {boolean} enabled @returns {TypingFormat} */
function formatPatch(format, enabled) {
  if (format === 'superscript' || format === 'subscript') {
    return { verticalAlign: enabled ? format : 'baseline' }
  }
  return { [format]: enabled }
}

/** @param {Paragraph[]} paragraphs @param {TextRange} range */
function* intersectedRuns(paragraphs, range) {
  let offset = 0
  for (const [paragraphIndex, paragraph] of paragraphs.entries()) {
    for (const [runIndex, run] of paragraph.runs.entries()) {
      const end = offset + run.text.length
      const from = Math.max(0, range.start - offset)
      const to = Math.min(run.text.length, range.end - offset)
      if (from < to && /[^\n]/.test(run.text.slice(from, to))) yield { paragraphIndex, runIndex, run, from, to }
      offset = end
    }
    offset += 1
    if (offset >= range.end) break
  }
}

/** An exclusive selection end at a paragraph's start leaves it untouched.
 * @param {Paragraph[]} paragraphs
 * @param {TextRange | undefined} range
 */
function paragraphBounds(paragraphs, range) {
  if (!range) return { start: 0, end: paragraphs.length - 1 }
  const start = locateOffset(paragraphs, range.start).index
  if (range.start === range.end) return { start, end: start }
  const end = locateOffset(paragraphs, range.end)
  return { start, end: Math.max(start, end.offset === 0 ? end.index - 1 : end.index) }
}

/** @template T
 * @param {T[]} values
 * @param {(a: T, b: T) => boolean} [equal]
 * @returns {T | 'mixed' | undefined}
 */
function uniformValue(values, equal = Object.is) {
  const first = values[0]
  return values.every((value) => equal(first, value)) ? first : 'mixed'
}

/** @param {Color | undefined} a @param {Color | undefined} b */
function sameColor(a, b) {
  return a === b || (a != null && b != null && a.r === b.r && a.g === b.g && a.b === b.b && a.a === b.a)
}

/** @param {ParagraphStyle['lineSpacing']} a @param {ParagraphStyle['lineSpacing']} b */
function sameSpacing(a, b) {
  if (!a || !b) return a === b
  return 'points' in a ? 'points' in b && a.points === b.points : 'percent' in b && a.percent === b.percent
}

/** @param {ParagraphStyle['tabStops']} a @param {ParagraphStyle['tabStops']} b */
function sameTabStops(a, b) {
  return (a?.length ?? 0) === (b?.length ?? 0) &&
    (a ?? []).every((stop, index) => stop.position === b?.[index].position && stop.alignment === b[index].alignment)
}

/** @param {Paragraph[]} paragraphs @param {TextRange | undefined} range */
function formatRuns(paragraphs, range) {
  if (range) return Array.from(intersectedRuns(paragraphs, range), ({ run }) => run)
  const runs = paragraphs.flatMap(({ runs }) => runs)
  const visible = runs.filter(({ text }) => /[^\n]/.test(text))
  if (visible.length > 0) return visible
  const blank = runs.filter(({ text }) => text === '')
  return blank.length > 0 ? blank : [defaultRun]
}

/**
 * @param {Paragraph[]} paragraphs
 * @param {TextRange} [range] The entire box when omitted.
 * @param {TypingFormat | undefined} [typingFormat]
 */
export function textFormatState(paragraphs, range, typingFormat) {
  const runs = range && range.start === range.end
    ? [{ ...inheritedRun(paragraphs, range), ...typingFormat }]
    : formatRuns(paragraphs, range)
  /** @type {Record<RunFormat, boolean | 'mixed'>} */
  const state = { bold: false, italic: false, underline: false, strikethrough: false, code: false, superscript: false, subscript: false }
  for (const format of formats) {
    const count = runs.filter((run) => hasFormat(run, format)).length
    state[format] = count === 0 ? false : count === runs.length ? true : 'mixed'
  }
  const bounds = paragraphBounds(paragraphs, range)
  const selected = paragraphs.slice(bounds.start, bounds.end + 1)
  return {
    ...state,
    fontFamily: uniformValue(runs.map(({ fontFamily }) => fontFamily ?? undefined)),
    fontSize: uniformValue(runs.map(({ fontSize }) => fontSize ?? undefined)),
    color: uniformValue(runs.map(({ color }) => color ?? undefined), sameColor),
    alignment: uniformValue(selected.map(({ style }) => style.alignment ?? 'left')) ?? 'left',
    listStyle: uniformValue(selected.map(({ listStyle }) => listStyle)) ?? 'none',
    indentLevel: uniformValue(selected.map(({ style }) => style.indentLevel ?? 0)) ?? 0,
    heading: uniformValue(selected.map(({ style }) => style.heading ?? undefined)),
    codeStepRanges: uniformValue(selected.map(({ style }) => style.codeStepRanges ?? undefined)),
    blockquote: uniformValue(selected.map(({ style }) => style.blockquote)) ?? false,
    codeBlock: uniformValue(selected.map(({ style }) => style.codeBlock)) ?? false,
    lineSpacing: uniformValue(selected.map(({ style }) => style.lineSpacing), sameSpacing),
    spaceBefore: uniformValue(selected.map(({ style }) => style.spaceBefore), sameSpacing),
    spaceAfter: uniformValue(selected.map(({ style }) => style.spaceAfter), sameSpacing),
    defaultTabSize: uniformValue(selected.map(({ style }) => style.defaultTabSize)),
    tabStops: uniformValue(selected.map(({ style }) => style.tabStops), sameTabStops),
  }
}

/** @param {Paragraph[]} paragraphs @param {TextRange} range @param {RunFormat} format @param {TypingFormat | undefined} typingFormat */
export function toggleTypingFormat(paragraphs, range, format, typingFormat) {
  const run = { ...inheritedRun(paragraphs, range), ...typingFormat }
  return { ...typingFormat, ...formatPatch(format, !hasFormat(run, format)) }
}

/** @param {Run[]} runs @param {Run} run */
function appendRun(runs, run) {
  const previous = runs.at(-1)
  if (previous?.text && run.text && !previous.text.endsWith('\n') && !run.text.startsWith('\n') &&
      sameRunFormatting(previous, run)) {
    runs[runs.length - 1] = { ...previous, text: previous.text + run.text }
  } else {
    runs.push(run)
  }
}

/** @param {Run} run @param {TypingFormat} patch */
function patchedRun(run, patch) {
  const fields = /** @type {(keyof TypingFormat)[]} */ (Object.keys(patch))
  const changed = fields.some((field) => field === 'color'
    ? !sameColor(run.color ?? undefined, patch.color)
    : (run[field] ?? undefined) !== patch[field])
  return changed ? { ...run, ...patch } : run
}

/**
 * @param {Paragraph[]} paragraphs
 * @param {TextRange | undefined} range
 * @param {TypingFormat} patch
 */
function applyRunPatch(paragraphs, range, patch) {
  if (!range) {
    let changed = false
    const edited = (paragraphs.length > 0 ? paragraphs : [defaultParagraph]).map((paragraph) => {
      const current = paragraph.runs.length > 0 ? paragraph.runs : [defaultRun]
      const runs = current.map((run) => run.text === '' || /[^\n]/.test(run.text) ? patchedRun(run, patch) : run)
      if (runs.every((run, index) => run === current[index])) return paragraph
      changed = true
      return { ...paragraph, runs }
    })
    return changed ? edited : paragraphs
  }

  const selected = Array.from(intersectedRuns(paragraphs, range), (part) => ({ ...part, edited: patchedRun(part.run, patch) }))
    .filter(({ run, edited }) => run !== edited)
  if (selected.length === 0) return paragraphs
  const edited = paragraphs.slice()
  let selectedIndex = 0
  while (selectedIndex < selected.length) {
    const { paragraphIndex } = selected[selectedIndex]
    const paragraph = paragraphs[paragraphIndex]
    /** @type {Run[]} */
    const runs = []
    for (const [runIndex, run] of paragraph.runs.entries()) {
      const part = selected[selectedIndex]
      if (part?.paragraphIndex !== paragraphIndex || part.runIndex !== runIndex) {
        appendRun(runs, run)
        continue
      }
      if (part.from > 0) appendRun(runs, { ...run, text: run.text.slice(0, part.from) })
      appendRun(runs, { ...part.edited, text: run.text.slice(part.from, part.to) })
      if (part.to < run.text.length) appendRun(runs, { ...run, text: run.text.slice(part.to) })
      selectedIndex += 1
    }
    edited[paragraphIndex] = { ...paragraph, runs }
  }
  return edited
}

/** Applies a uniform format to the selection, or the whole box without a range.
 * A mixed selection is enabled on the first toggle.
 * @param {Paragraph[]} paragraphs
 * @param {TextRange | undefined} range
 * @param {RunFormat} format
 */
export function toggleTextFormat(paragraphs, range, format) {
  const runs = formatRuns(paragraphs, range)
  return applyRunPatch(paragraphs, range, formatPatch(format, !runs.every((run) => hasFormat(run, format))))
}

/** @param {Paragraph[]} paragraphs @param {TextRange | undefined} range @param {RunStylePatch} patch */
export function applyRunStyle(paragraphs, range, patch) {
  return applyRunPatch(paragraphs, range, patch)
}

/** @param {number} level */
function boundedIndent(level) {
  return Math.min(8, Math.max(0, Math.trunc(level)))
}

/** @param {Paragraph[]} paragraphs @param {TextRange | undefined} range @param {ParagraphStylePatch} patch */
export function applyParagraphStyle(paragraphs, range, patch) {
  const original = paragraphs.length > 0 ? paragraphs : [defaultParagraph]
  const { start, end } = paragraphBounds(original, range)
  const { listStyle, indentLevel, indentDelta, ...fields } = patch
  let changed = false
  const edited = original.map((paragraph, index) => {
    if (index < start || index > end) return paragraph
    const previous = paragraph.style
    const newIndent = indentLevel ?? (indentDelta === undefined ? undefined : (previous.indentLevel ?? 0) + indentDelta)
    const style = { ...previous, ...fields }
    if (newIndent !== undefined && Number.isFinite(newIndent)) style.indentLevel = boundedIndent(newIndent)
    if ((listStyle === undefined || listStyle === paragraph.listStyle) &&
      (style.alignment ?? 'left') === (previous.alignment ?? 'left') && style.indentLevel === previous.indentLevel &&
      (style.heading ?? undefined) === (previous.heading ?? undefined) && style.blockquote === previous.blockquote &&
      style.codeBlock === previous.codeBlock && (style.codeStepRanges ?? undefined) === (previous.codeStepRanges ?? undefined) &&
      sameSpacing(style.lineSpacing, previous.lineSpacing) && sameSpacing(style.spaceBefore, previous.spaceBefore) &&
      sameSpacing(style.spaceAfter, previous.spaceAfter) && style.defaultTabSize === previous.defaultTabSize &&
      sameTabStops(style.tabStops, previous.tabStops)) return paragraph
    changed = true
    return { ...paragraph, listStyle: listStyle ?? paragraph.listStyle, style }
  })
  return changed ? edited : paragraphs
}

/** @param {Paragraph[]} paragraphs */
export function paragraphListMarkers(paragraphs) {
  let orderedIndex = 0
  return paragraphs.map(({ listStyle }) => {
    if (listStyle === 'ordered') return `${++orderedIndex}.`
    orderedIndex = 0
    return listStyle === 'unordered' ? '•' : ''
  })
}

/** @param {Run[]} runs @param {number} start @param {number} end */
function sliceRuns(runs, start, end) {
  let cursor = 0
  return runs.flatMap((run) => {
    const from = Math.max(start - cursor, 0)
    const to = Math.min(end - cursor, run.text.length)
    cursor += run.text.length
    return from < to ? [{ ...run, text: run.text.slice(from, to) }] : []
  })
}

/**
 * Splices a native textarea edit into the run model. Paragraphs outside the edit
 * and surviving runs on both sides retain their metadata.
 * @param {Paragraph[]} paragraphs
 * @param {TextReplacement} change
 * @param {TypingFormat | undefined} [typingFormat]
 */
export function replaceTextRange(paragraphs, change, typingFormat) {
  if (change.start === change.end && change.text === '') return paragraphs
  const start = locateOffset(paragraphs, change.start)
  const end = locateOffset(paragraphs, change.end)
  const first = paragraphs[start.index] ?? defaultParagraph
  const last = paragraphs[end.index] ?? first
  const prefix = sliceRuns(first.runs, 0, start.offset)
  const suffix = sliceRuns(last.runs, end.offset, end.length)
  const typingRun = { ...inheritedRun(paragraphs, change), ...typingFormat }
  const lines = change.text.split('\n')
  const replacement = lines.map((line, index) => {
    const isFirst = index === 0
    const isLast = index === lines.length - 1
    if (isFirst && !isLast && line === '' && start.offset === start.length && start.index === end.index) return first
    if (isLast && start.index !== end.index && end.offset === 0 && line === '' && (!isFirst || start.offset === 0)) return last
    /** @type {Run[]} */
    const runs = []
    if (isFirst) prefix.forEach((run) => appendRun(runs, run))
    if (line) appendRun(runs, { ...typingRun, text: line })
    if (isLast) suffix.forEach((run) => appendRun(runs, run))
    if (runs.length === 0) runs.push({ ...typingRun, text: '' })
    const source = isLast && !isFirst && start.index !== end.index ? last : first
    return { ...source, runs }
  })
  return [...paragraphs.slice(0, start.index), ...replacement, ...paragraphs.slice(end.index + 1)]
}

/**
 * Prefers the browser's pre-edit selection and post-edit caret. A plain string
 * diff cannot tell which of two identically spelled styled ranges changed.
 * @param {string} before
 * @param {string} after
 * @param {(TextRange & {inputType: string}) | undefined} capture
 * @param {number} caretAfter
 * @returns {TextReplacement | null}
 */
export function detectTextReplacement(before, after, capture, caretAfter) {
  /** @param {string} text @param {number} offset */
  function isCodePointBoundary(text, offset) {
    const previous = text.codePointAt(offset - 1)
    return previous === undefined || previous <= 0xffff
  }

  /** @param {number} start @param {number} end */
  function candidate(start, end) {
    const afterEnd = after.length - (before.length - end)
    if (start < 0 || end < start || end > before.length || afterEnd < start ||
        !isCodePointBoundary(before, start) || !isCodePointBoundary(before, end) ||
        !isCodePointBoundary(after, start) || !isCodePointBoundary(after, afterEnd) ||
        !after.startsWith(before.slice(0, start)) || after.slice(afterEnd) !== before.slice(end)) return null
    return { start, end, text: after.slice(start, afterEnd) }
  }

  if (capture) {
    const { start, end, inputType } = capture
    if (inputType.startsWith('delete') && start === end && before.length > after.length) {
      const deletion = candidate(caretAfter, caretAfter + before.length - after.length)
      if (deletion) return deletion
    }
    const selectedEdit = candidate(start, end)
    if (selectedEdit && start + selectedEdit.text.length === caretAfter) {
      return start === end && selectedEdit.text === '' ? null : selectedEdit
    }
  }
  if (before === after) return null

  let prefix = 0
  while (prefix < before.length && prefix < after.length && before[prefix] === after[prefix]) prefix += 1
  if (!isCodePointBoundary(before, prefix) || !isCodePointBoundary(after, prefix)) prefix -= 1
  const matchedSuffix = after.slice(caretAfter)
  if (caretAfter >= 0 && before.endsWith(matchedSuffix)) {
    const anchored = candidate(Math.min(prefix, caretAfter), before.length - matchedSuffix.length)
    if (anchored) return anchored
  }
  let suffix = 0
  while (suffix < before.length - prefix && suffix < after.length - prefix &&
    before[before.length - suffix - 1] === after[after.length - suffix - 1]) suffix += 1
  if (!isCodePointBoundary(before, before.length - suffix) || !isCodePointBoundary(after, after.length - suffix)) suffix -= 1
  return { start: prefix, end: before.length - suffix, text: after.slice(prefix, after.length - suffix) }
}
