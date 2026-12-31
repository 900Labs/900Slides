import assert from 'node:assert/strict'
import test from 'node:test'
import {
  applyParagraphStyle,
  applyRunStyle,
  canRetainTableCell,
  detectTextReplacement,
  paragraphListMarkers,
  replaceTextRange,
  tableCellParagraphs,
  textFormatState,
  textFromParagraphs,
  toggleTextFormat,
  toggleTypingFormat,
} from './textBoxEditing.js'

const run = (text, format = {}) => ({
  text, bold: false, italic: false, underline: false, strikethrough: false,
  verticalAlign: 'baseline', code: false, ...format,
})
const paragraph = (runs, style = {}, listStyle = 'none') => ({
  runs, listStyle, style: { blockquote: false, codeBlock: false, indentLevel: 0, ...style },
})

test('a mixed selection formats exactly its characters across runs and paragraphs', () => {
  const first = run('ABCD', { bold: true, fontFamily: 'Georgia', fontSize: 457200 })
  const middle = run('EF', {
    italic: true, color: { r: 1, g: 2, b: 3, a: 255 },
    link: { url: 'https://example.test', display: 'EF' },
  })
  const last = run('GHJK', { underline: true, verticalAlign: 'subscript' })
  const original = [
    paragraph([first, middle], { indentLevel: 2 }, 'ordered'),
    paragraph([last], { blockquote: true }),
    paragraph([run('Again')]),
  ]
  const range = { start: 2, end: 9 }
  assert.equal(textFormatState(original, range).bold, 'mixed')
  const bold = toggleTextFormat(original, range, 'bold')
  assert.equal(textFormatState(bold, range).bold, true)
  assert.deepEqual(bold, [
    { ...original[0], runs: [first, { ...middle, bold: true }] },
    { ...original[1], runs: [{ ...last, text: 'GH', bold: true }, { ...last, text: 'JK' }] },
    original[2],
  ])
  assert.equal(bold[2], original[2])
  const cleared = toggleTextFormat(bold, range, 'bold')
  assert.equal(textFormatState(cleared, range).bold, false)
  assert.deepEqual(cleared, [
    { ...original[0], runs: [{ ...first, text: 'AB' }, { ...first, text: 'CD', bold: false }, middle] },
    original[1], original[2],
  ])
  assert.equal(textFromParagraphs(cleared), textFromParagraphs(original))
})

test('vertical alignment and code toggles preserve bold, underline and adjacent positions', () => {
  const base = [
    paragraph([run('abcd', { bold: true, underline: true, verticalAlign: 'subscript' })]),
  ]
  const range = { start: 1, end: 3 }
  let edited = toggleTextFormat(base, range, 'superscript')
  edited = toggleTextFormat(edited, range, 'code')
  assert.deepEqual(edited[0].runs, [
    { ...base[0].runs[0], text: 'a' },
    { ...base[0].runs[0], text: 'bc', verticalAlign: 'superscript', code: true },
    { ...base[0].runs[0], text: 'd' },
  ])
  assert.equal(textFormatState(edited, range).subscript, false)
})

test('blank lines and a soft line break carry no selectable formatting', () => {
  const original = [paragraph([run('A'), run('\n'), run('B')]), paragraph([]), paragraph([run('C')])]
  assert.equal(toggleTextFormat(original, { start: 1, end: 2 }, 'bold'), original)
  assert.equal(toggleTextFormat(original, { start: 3, end: 5 }, 'bold'), original)
  const edited = toggleTextFormat(original, { start: 0, end: 6 }, 'bold')
  assert.deepEqual(edited[0].runs, [run('A', { bold: true }), run('\n'), run('B', { bold: true })])
  assert.equal(textFormatState(edited, { start: 0, end: 6 }).bold, true)
})

test('typing after a collapsed toggle inherits its pending style without restyling surrounding text', () => {
  const original = [paragraph([run('AB', { bold: true, fontFamily: 'Georgia' }), run('CD', { italic: true })])]
  const range = { start: 2, end: 2 }
  const format = toggleTypingFormat(original, range, 'underline')
  const edited = replaceTextRange(original, { ...range, text: 'X' }, format)
  assert.deepEqual(edited[0].runs, [
    original[0].runs[0],
    run('X', { bold: true, fontFamily: 'Georgia', underline: true }),
    original[0].runs[1],
  ])
  assert.equal(textFormatState(original, range, format).underline, true)
})

test('native paste replaces the selected repetition and preserves its untouched twins', () => {
  const before = [paragraph([run('AA', { bold: true }), run('AA', { italic: true }), run('AA', { underline: true })])]
  const change = detectTextReplacement('AAAAAA', 'AAAA', { start: 2, end: 4, inputType: 'insertFromPaste' }, 2)
  assert.deepEqual(change, { start: 2, end: 4, text: '' })
  assert.deepEqual(replaceTextRange(before, change)[0].runs, [before[0].runs[0], before[0].runs[2]])
  const identical = detectTextReplacement('AAAAAA', 'AAAAAA', { start: 1, end: 5, inputType: 'insertFromPaste' }, 5)
  assert.deepEqual(identical, { start: 1, end: 5, text: 'AAAA' })
  assert.deepEqual(replaceTextRange(before, identical)[0].runs, [run('AAAAA', { bold: true }), run('A', { underline: true })])
})

test('multiline paste preserves the run fragments on either side and the later paragraph', () => {
  const original = [
    paragraph([run('AB', { bold: true }), run('CD', { italic: true })], { indentLevel: 1 }),
    paragraph([run('EF', { strikethrough: true }), run('GH', { underline: true })], { blockquote: true }, 'unordered'),
    paragraph([run('Finish')], { heading: 'h2' }),
  ]
  const before = textFromParagraphs(original)
  const change = detectTextReplacement(before, 'AB1\n2\n3GH\nFinish', { start: 2, end: 7, inputType: 'insertFromPaste' }, 7)
  assert.deepEqual(change, { start: 2, end: 7, text: '1\n2\n3' })
  const after = replaceTextRange(original, change)
  assert.deepEqual(after, [
    { ...original[0], runs: [original[0].runs[0], run('1', { italic: true })] },
    { ...original[0], runs: [run('2', { italic: true })] },
    { ...original[1], runs: [run('3', { italic: true }), original[1].runs[1]] },
    original[2],
  ])
  assert.equal(after[3], original[2])
})

test('Return in mixed text preserves the next run and starts trailing blank lines with a typing style', () => {
  const original = [paragraph([run('AB', { bold: true }), run('CD', { italic: true })], { heading: 'h2' })]
  const split = replaceTextRange(original, { start: 2, end: 2, text: '\n' })
  assert.deepEqual(split.map(({ runs }) => runs), [[original[0].runs[0]], [original[0].runs[1]]])
  const trailing = replaceTextRange(original, { start: 4, end: 4, text: '\n' })
  const typed = replaceTextRange(JSON.parse(JSON.stringify(trailing)), { start: 5, end: 5, text: 'E' })
  assert.deepEqual(typed[0], original[0])
  assert.deepEqual(typed[1], { ...original[0], runs: [run('E', { italic: true })] })
})

test('deleting a paragraph from its start leaves the following paragraph intact', () => {
  const first = paragraph([run('Same')], {}, 'ordered')
  const second = paragraph([run('Same', { underline: true })], { heading: 'h3' })
  const updated = replaceTextRange([first, second], { start: 0, end: 5, text: '' })
  assert.equal(updated[0], second)
})

test('deletion and composition use the browser caret and initial selection with repeated text', () => {
  const words = [paragraph([run('aaa', { bold: true }), run('aaa', { italic: true })])]
  const backspace = detectTextReplacement('aaaaaa', 'aaaaa', { start: 4, end: 4, inputType: 'deleteContentBackward' }, 3)
  assert.deepEqual(backspace, { start: 3, end: 4, text: '' })
  assert.deepEqual(replaceTextRange(words, backspace)[0].runs, [words[0].runs[0], run('aa', { italic: true })])
  const composing = { start: 1, end: 4, inputType: 'insertCompositionText' }
  const finalChange = detectTextReplacement('aaaaaa', 'a日本aa', composing, 3)
  assert.deepEqual(finalChange, { start: 1, end: 4, text: '日本' })
  assert.deepEqual(replaceTextRange(words, finalChange)[0].runs, [run('a日本', { bold: true }), run('aa', { italic: true })])
})

test('fallback diff leaves surrogate pairs whole so they can have different styles', () => {
  const original = [paragraph([run('a'), run('😀', { bold: true }), run('b', { italic: true })])]
  const fallback = detectTextReplacement('a😀b', 'a😁b', undefined, 3)
  assert.deepEqual(fallback, { start: 1, end: 3, text: '😁' })
  assert.deepEqual(replaceTextRange(original, fallback, { underline: true })[0].runs,
    [original[0].runs[0], run('😁', { bold: true, underline: true }), original[0].runs[2]])
})

test('font, size, and color format only the selected UTF-16 range and preserve other run fields', () => {
  const first = run('A😀B', { bold: true, fontFamily: 'Georgia', fontSize: 24 * 12700 })
  const second = run('CD', { italic: true, link: { url: 'https://example.test', display: 'CD' } })
  const third = run('EF', { underline: true })
  const paragraphs = [paragraph([first, second]), paragraph([third])]
  const range = { start: 1, end: 8 }
  const style = { fontFamily: 'Avenir', fontSize: 36.5 * 12700, color: { r: 12, g: 34, b: 56, a: 192 } }
  assert.equal(textFormatState(paragraphs, range).fontFamily, 'mixed')
  assert.equal(textFormatState(paragraphs, range).fontSize, 'mixed')

  const edited = applyRunStyle(paragraphs, range, style)
  assert.deepEqual(edited[0].runs, [{ ...first, text: 'A' }, { ...first, ...style, text: '😀B' }, { ...second, ...style }])
  assert.deepEqual(edited[1].runs, [{ ...third, ...style, text: 'E' }, { ...third, text: 'F' }])
  assert.equal(textFromParagraphs(edited), textFromParagraphs(paragraphs))
  assert.deepEqual(textFormatState(edited, range).color, style.color)
  assert.equal(textFormatState(edited, range).fontSize, style.fontSize)

  const reset = applyRunStyle(edited, range, { fontFamily: undefined, fontSize: undefined, color: undefined })
  assert.deepEqual(JSON.parse(JSON.stringify(reset[0].runs)), [{ ...first, text: 'A' }, run('😀B', { bold: true }), second])
  assert.equal(textFormatState(reset, range).fontFamily, undefined)
})

test('whole-box formatting keeps a run style in empty paragraphs for later typing', () => {
  const paragraphs = [paragraph([run('One', { bold: true })]), paragraph([])]
  const color = { r: 12, g: 34, b: 56, a: 255 }
  const formatted = applyRunStyle(paragraphs, undefined, { fontFamily: 'Georgia', color })
  assert.deepEqual(formatted[0].runs, [run('One', { bold: true, fontFamily: 'Georgia', color })])
  assert.deepEqual(formatted[1].runs, [run('', { fontFamily: 'Georgia', color })])
  assert.deepEqual(textFormatState(formatted).color, color)
  const typed = replaceTextRange(JSON.parse(JSON.stringify(formatted)), { start: 4, end: 4, text: 'Two' })
  assert.deepEqual(typed[1].runs, [run('Two', { fontFamily: 'Georgia', color })])
})

test('typing can pick a font, size and color or reset inherited styles at the caret', () => {
  const hue = { r: 12, g: 34, b: 56, a: 255 }
  const paragraphs = [paragraph([run('AB', { bold: true, fontFamily: 'Georgia', color: hue })])]
  const caret = { start: 1, end: 1 }
  const typing = { fontFamily: undefined, fontSize: 18 * 12700, color: undefined }
  const state = textFormatState(paragraphs, caret, typing)
  assert.equal(state.fontFamily, undefined)
  assert.equal(state.fontSize, typing.fontSize)
  assert.equal(state.color, undefined)
  assert.equal(state.bold, true)
  const edited = replaceTextRange(paragraphs, { ...caret, text: 'X' }, typing)
  assert.deepEqual(edited[0].runs, [
    { ...paragraphs[0].runs[0], text: 'A' }, run('X', { bold: true, ...typing }), { ...paragraphs[0].runs[0], text: 'B' },
  ])
})

test('snapshot nulls use theme defaults and equal color channels report one selection value', () => {
  const defaults = paragraph([run('a', { fontFamily: null, fontSize: null, color: null }), run('b')])
  const state = textFormatState([defaults])
  assert.equal(state.fontFamily, undefined)
  assert.equal(state.fontSize, undefined)
  assert.equal(state.color, undefined)
  const color = { r: 1, g: 2, b: 3, a: 255 }
  const reordered = { a: 255, b: 3, g: 2, r: 1 }
  const colored = paragraph([run('a', { color }), run('b', { color: reordered })])
  assert.deepEqual(textFormatState([colored]).color, color)
})

test('paragraph formatting addresses soft breaks, blank paragraphs, and exclusive selection ends', () => {
  const original = [
    paragraph([run('A'), run('\n'), run('BC')], { heading: 'h2', indentLevel: 8, codeStepRanges: '1' }, 'ordered'),
    paragraph([], { alignment: 'center', indentLevel: 2, blockquote: true }),
    paragraph([run('DEF')], { indentLevel: 0 }),
  ]
  const selected = { start: 2, end: 6 }
  assert.equal(textFromParagraphs(original), 'A\nBC\n\nDEF')
  assert.equal(textFormatState(original, selected).alignment, 'mixed')
  assert.equal(textFormatState(original, selected).blockquote, 'mixed')
  assert.equal(textFormatState(original, selected).heading, 'mixed')
  const format = { alignment: 'right', listStyle: 'unordered', indentDelta: 1, codeBlock: true, heading: undefined }
  const edited = applyParagraphStyle(original, selected, format)
  assert.deepEqual(edited.slice(0, 2).map(({ style, listStyle }) => [style.alignment, style.indentLevel, listStyle]), [
    ['right', 8, 'unordered'], ['right', 3, 'unordered'],
  ])
  assert.equal(edited[0].runs, original[0].runs)
  assert.equal(edited[0].style.heading, undefined)
  assert.equal(edited[0].style.codeBlock, true)
  assert.equal(edited[0].style.codeStepRanges, '1')
  assert.equal(edited[1].style.blockquote, true)
  assert.equal(edited[2], original[2])
  assert.equal(textFormatState(edited, { start: 5, end: 5 }).indentLevel, 3)
  const whole = applyParagraphStyle(edited, undefined, { indentDelta: -1 })
  assert.deepEqual(whole.map(({ style }) => style.indentLevel), [7, 2, 0])
})

test('ordered markers restart after a plain or unordered paragraph', () => {
  const styles = ['none', 'ordered', 'ordered', 'none', 'ordered', 'unordered', 'ordered', 'ordered']
  assert.deepEqual(paragraphListMarkers(styles.map((style) => paragraph([], {}, style))), [
    '', '1.', '2.', '', '1.', '•', '1.', '2.',
  ])
})

test('stepped ranges apply to the selected code paragraphs without restoring stale styles', () => {
  const box = [
    paragraph([run('A')], { codeBlock: true, codeStepRanges: '1', alignment: 'center' }),
    paragraph([run('B')], { codeBlock: true, codeStepRanges: '2', indentLevel: 1 }),
    paragraph([run('C')]),
  ]
  const selection = { start: 0, end: 3 }
  assert.equal(textFormatState(box, selection).codeStepRanges, 'mixed')
  const updated = applyParagraphStyle(box, selection, { codeStepRanges: '1|2' })
  assert.equal(textFormatState(updated, selection).codeStepRanges, '1|2')
  assert.equal(updated[0].style.alignment, 'center')
  assert.equal(updated[1].style.indentLevel, 1)
  assert.equal(updated[2], box[2])
  const cleared = applyParagraphStyle(updated, selection, { codeStepRanges: undefined })
  assert.equal(textFormatState(cleared, selection).codeStepRanges, undefined)
})

test('legacy table cells preserve alignment, header styling and blank lines when first formatted', () => {
  const legacy = { text: 'Row\r\n\r\nHeader', align: 'center' }
  const paragraphs = tableCellParagraphs(legacy, true)
  assert.equal(textFromParagraphs(paragraphs), 'Row\n\nHeader')
  assert.deepEqual(paragraphs.map(({ style }) => style.alignment), ['center', 'center', 'center'])

  const edited = toggleTextFormat(paragraphs, { start: 5, end: 9 }, 'bold')
  assert.deepEqual(edited[0].runs, [run('Row', { bold: true })])
  assert.deepEqual(edited[2].runs, [run('Head'), run('er', { bold: true })])
  assert.equal(textFromParagraphs(edited), textFromParagraphs(paragraphs))
})

test('rich table cells keep neighboring styles while replacing formatted Unicode text', () => {
  const color = { r: 0, g: 90, b: 140, a: 255 }
  const richText = [
    paragraph([run('Key ', { bold: true }), run('🗝', { color, italic: true }), run('!')]),
    paragraph([run('Second', { underline: true })], { alignment: 'right' }),
  ]
  const cell = { text: textFromParagraphs(richText), richText, align: 'left' }
  const original = tableCellParagraphs(cell, false)
  assert.equal(original, richText)

  const replacement = detectTextReplacement(cell.text, 'Key Value!\nSecond', {
    start: 4, end: 6, inputType: 'insertText',
  }, 9)
  const edited = replaceTextRange(original, replacement)
  assert.deepEqual(edited[0].runs, [
    run('Key ', { bold: true }), run('Value', { color, italic: true }), run('!'),
  ])
  assert.equal(edited[1], richText[1])
  assert.equal(textFromParagraphs(edited), 'Key Value!\nSecond')
})

test('cell selection survives snapshot text and formatting changes to the same table', () => {
  const shape = (text, id) => ({
    kind: 'table',
    value: {
      id,
      transform: { frame: { x: 0, y: 0, width: 100, height: 100 }, rotation: 0 },
      rows: [{ height: 100, cells: [{ text, richText: [paragraph([run(text, { bold: true })])] }] }],
      columnWidths: [100],
    },
  })
  const cell = { shapeIndex: 0, row: 0, col: 0 }
  const before = { id: 'slide-1', shapes: [shape('before', 'table-1')] }
  const after = { id: 'slide-1', shapes: [shape('after', 'table-1')] }
  assert.equal(canRetainTableCell(before, after, cell), true)
  assert.equal(canRetainTableCell(after, before, cell), true)
  assert.equal(canRetainTableCell(before, { ...after, id: 'slide-2' }, cell), false)
  assert.equal(canRetainTableCell(before, { ...after, shapes: [shape('after', 'table-2')] }, cell), false)
  assert.equal(canRetainTableCell(before, { ...after, shapes: [] }, cell), false)
  assert.equal(canRetainTableCell(before, after, { ...cell, col: 1 }), false)

  const legacy = { ...before, shapes: [shape('before')] }
  const legacyAfter = { ...after, shapes: [shape('after')] }
  assert.equal(canRetainTableCell(legacy, legacyAfter, cell), true)
  legacyAfter.shapes[0].value.transform.frame.x = 50
  assert.equal(canRetainTableCell(legacy, legacyAfter, cell), false)

  const { value } = after.shapes[0]
  const addedRow = { ...after, shapes: [{ kind: 'table', value: { ...value, rows: [...value.rows, ...value.rows] } }] }
  assert.equal(canRetainTableCell(before, addedRow, cell), false)
  assert.equal(canRetainTableCell(addedRow, before, cell), false)
  value.rows[0].cells.push({ text: '' })
  value.columnWidths.push(100)
  assert.equal(canRetainTableCell(before, after, cell), false)
})

test('selected table paragraphs retain independent spacing and tab styles during text replacement', () => {
  const original = [
    paragraph([run('One')], { lineSpacing: { percent: 115000 }, spaceBefore: { points: 200 } }),
    paragraph([run('Two', { bold: true })], {
      lineSpacing: { points: 1350 }, spaceAfter: { percent: 50000 },
      defaultTabSize: 457200, tabStops: [{ position: 914400, alignment: 'right' }],
    }),
  ]
  assert.equal(textFormatState(original).lineSpacing, 'mixed')
  const range = { start: 4, end: 7 }
  const patch = {
    lineSpacing: { percent: 125000 },
    tabStops: [{ position: 914400, alignment: 'decimal' }],
  }
  const edited = applyParagraphStyle(original, range, patch)
  assert.equal(edited[0], original[0])
  assert.deepEqual(edited[1].style.spaceAfter, { percent: 50000 })
  assert.deepEqual(textFormatState(edited, range).tabStops, patch.tabStops)
  assert.equal(applyParagraphStyle(edited, range, structuredClone(patch)), edited)

  const inserted = replaceTextRange(edited, { start: 6, end: 6, text: '\t' })
  assert.equal(textFromParagraphs(inserted), 'One\nTw\to')
  assert.equal(inserted[1].style, edited[1].style)
  assert.equal(inserted[1].runs[0].bold, true)

  const reset = applyParagraphStyle(inserted, range, {
    lineSpacing: undefined, tabStops: undefined, defaultTabSize: undefined,
  })
  assert.equal(reset[1].style.lineSpacing, undefined)
  assert.equal(reset[1].style.defaultTabSize, undefined)
  assert.equal(reset[1].style.tabStops, undefined)
  assert.deepEqual(reset[1].style.spaceAfter, { percent: 50000 })
})
