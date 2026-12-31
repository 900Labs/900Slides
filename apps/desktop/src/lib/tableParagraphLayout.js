/** @typedef {import('./types').ParagraphSpacingDto} ParagraphSpacing */
/** @typedef {import('./types').RunDto} Run */
/** @typedef {import('./types').TabStopDto} TabStop */

export const EMU_PER_POINT = 12700
const EMU_PER_PIXEL = 9525
const DEFAULT_TAB_INTERVAL = 36 * EMU_PER_POINT
const NATURAL_LINE_HEIGHT = 1.25
const MAX_SPACING_POINTS = 158400
const MAX_SPACING_PERCENT = 1000000

/**
 * Five decimal places in points are enough to recover every whole EMU.
 * Avoid showing the long repeating fractions produced by Office conversion.
 * @param {number} emu
 */
export function tabPositionPoints(emu) {
  return Number((emu / EMU_PER_POINT).toFixed(5))
}

/** @param {ParagraphSpacing | undefined} spacing */
export function spacingInputValue(spacing) {
  if (!spacing) return ''
  return 'points' in spacing ? `${spacing.points / 100} pt` : `${spacing.percent / 1000}%`
}

/**
 * Blank input resets the value. Undefined indicates invalid input.
 * @param {string} input
 * @returns {ParagraphSpacing | null | undefined}
 */
export function parseSpacingInput(input) {
  if (!input.trim()) return null
  const match = input.trim().match(/^(\d+(?:[.,]\d+)?|[.,]\d+)\s*(pt|%)$/i)
  if (!match) return undefined
  const amount = Number(match[1].replace(',', '.'))
  const unit = match[2].toLowerCase()
  const value = Math.round(amount * (unit === 'pt' ? 100 : 1000))
  if (!Number.isSafeInteger(value) || value > (unit === 'pt' ? MAX_SPACING_POINTS : MAX_SPACING_PERCENT)) return undefined
  return unit === 'pt' ? { points: value } : { percent: value }
}

/** @param {ParagraphSpacing | undefined} value @param {boolean} line */
export function spacingCss(value, line = false) {
  if (!value) return undefined
  if ('points' in value) return `${value.points / 100}pt`
  const factor = value.percent / 100000
  return line ? String(value.percent * NATURAL_LINE_HEIGHT / 100000) : `${factor}em`
}

/**
 * Groups tab-delimited text across run boundaries, preserving all typography.
 * Newlines restart the tab cursor. Decimal stops align to the first dot or
 * comma, and use the field end if neither is present.
 * @param {Run[]} runs
 */
export function tabbedRunLines(runs) {
  /** @type {Run[][][]} */
  const lines = [[[]]]
  for (const run of runs) {
    for (const part of run.text.split(/([\t\n])/)) {
      if (part === '\n') lines.push([[]])
      else if (part === '\t') lines.at(-1)?.push([])
      else if (part) lines.at(-1)?.at(-1)?.push({ ...run, text: part })
    }
  }
  return lines.map((fields) => fields.map((field) => {
    const index = field.findIndex(({ text }) => /[.,]/.test(text))
    if (index < 0) return { beforeDecimal: field, afterDecimal: [] }
    const run = field[index]
    const split = run.text.search(/[.,]/)
    return {
      beforeDecimal: [...field.slice(0, index), ...(split ? [{ ...run, text: run.text.slice(0, split) }] : [])],
      afterDecimal: [{ ...run, text: run.text.slice(split) }, ...field.slice(index + 1)],
    }
  }))
}

/**
 * Returns the nonnegative gap before each tab field, in local CSS pixels.
 * Stops behind the current cursor are skipped. A stop whose aligned field
 * would overlap earlier text falls back to the current cursor.
 * @param {Array<{width: number, beforeDecimal: number}>} fields
 * @param {TabStop[]} stops
 * @param {number | undefined} defaultTabSize
 */
export function tabFieldGaps(fields, stops, defaultTabSize) {
  const sorted = [...stops].sort((a, b) => a.position - b.position)
  const interval = (defaultTabSize && defaultTabSize > 0 ? defaultTabSize : DEFAULT_TAB_INTERVAL) / EMU_PER_PIXEL
  let cursor = 0
  let previousStop = -Infinity
  return fields.map(({ width, beforeDecimal }, index) => {
    if (index === 0) {
      cursor = width
      return 0
    }
    const stop = sorted.find(({ position }) => position / EMU_PER_PIXEL > Math.max(cursor, previousStop))
    const position = stop ? stop.position / EMU_PER_PIXEL : (Math.floor(Math.max(cursor, previousStop) / interval) + 1) * interval
    const alignment = stop?.alignment ?? 'left'
    const offset = alignment === 'decimal' ? beforeDecimal :
      alignment === 'right' ? width : alignment === 'center' ? width / 2 : 0
    const gap = Math.max(0, position - offset - cursor)
    previousStop = position
    cursor += gap + width
    return gap
  })
}

/**
 * Constrain a trailing field only when its natural width would overflow.
 * Earlier fields keep their positions and the wrapped field keeps its offset.
 * @param {number} available
 * @param {Array<{width: number}>} fields
 * @param {number[]} gaps
 */
export function trailingTabLimit(available, fields, gaps) {
  const width = fields.at(-1)?.width
  if (width === undefined || fields.length < 2 || available <= 0) return undefined
  const occupied = fields.reduce((total, field, index) => total + field.width + gaps[index], 0)
  if (occupied <= available) return undefined
  const room = available - (occupied - width)
  return room > 0 ? { width: room, breakBefore: false } : { width: available, breakBefore: true }
}

/**
 * Uses untransformed element widths so the same tab stops are applied in the
 * editor, scaled Presenter, and scaled Audience views.
 * @param {HTMLElement} element
 * @param {{stops: TabStop[], defaultTabSize?: number, fieldCount: number}} config
 */
export function layoutTabFields(element, config) {
  /** @type {ResizeObserver | undefined} */
  let observer
  /** @type {HTMLElement[]} */
  let fields = []
  /** @param {Element | null} node */
  const width = (node) => node ? Number.parseFloat(getComputedStyle(node).width) || 0 : 0
  const measure = () => {
    const trailing = fields.at(-1)
    if (!trailing) return
    delete trailing.dataset.wrap
    trailing.style.maxWidth = ''
    const metrics = fields.map((field) => ({
      width: width(field),
      beforeDecimal: width(field.firstElementChild),
    }))
    const gaps = tabFieldGaps(metrics, config.stops, config.defaultTabSize)
    const limit = trailingTabLimit(width(element), metrics, gaps)
    fields.forEach((field, index) => {
      field.style.marginInlineStart = `${gaps[index]}px`
    })
    if (limit) {
      trailing.dataset.wrap = limit.breakBefore ? 'new-line' : 'within-field'
      trailing.style.maxWidth = `${limit.width}px`
      if (limit.breakBefore) trailing.style.marginInlineStart = '0px'
    }
  }
  const observe = () => {
    observer?.disconnect()
    fields = Array.from(element.querySelectorAll(':scope > [data-tab-field]'))
    observer = new ResizeObserver(measure)
    observer.observe(element)
    fields.forEach((field) => {
      observer?.observe(field)
      if (field.firstElementChild) observer?.observe(field.firstElementChild)
    })
    measure()
  }
  observe()
  return {
    /** @param {typeof config} next */
    update(next) {
      config = next
      observe()
    },
    destroy() {
      observer?.disconnect()
    },
  }
}
