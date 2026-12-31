import assert from 'node:assert/strict'
import test from 'node:test'
import {
  EMU_PER_POINT,
  parseSpacingInput,
  spacingCss,
  spacingInputValue,
  tabbedRunLines,
  tabFieldGaps,
  tabPositionPoints,
  trailingTabLimit,
} from './tableParagraphLayout.js'

test('tab position inputs retain whole EMUs after Impress rounds a decimal stop', () => {
  assert.equal(tabPositionPoints(609480), 47.99055)
  for (const emu of [-2147483648, -1, 0, 1, 228600, 609480, 609600, 2147483647]) {
    assert.equal(Math.round(tabPositionPoints(emu) * EMU_PER_POINT), emu)
  }
})

test('spacing preserves point and percent units from inspector to canvas', () => {
  const points = parseSpacingInput('12.35 pt')
  const percent = parseSpacingInput('117,25%')
  assert.deepEqual(points, { points: 1235 })
  assert.deepEqual(percent, { percent: 117250 })
  assert.equal(spacingInputValue(percent), '117.25%')
  assert.equal(spacingCss(points), '12.35pt')
  assert.equal(spacingCss(percent, true), '1.465625')
  assert.equal(spacingCss(percent), '1.1725em')
  assert.equal(parseSpacingInput('  '), null)
  assert.equal(parseSpacingInput('12'), undefined)
  assert.equal(parseSpacingInput('-20%'), undefined)
  assert.deepEqual(parseSpacingInput('1584 pt'), { points: 158400 })
  assert.equal(parseSpacingInput('1584.01 pt'), undefined)
  assert.equal(parseSpacingInput('1000.01%'), undefined)
})

test('tabs group styled runs across boundaries and restart after soft breaks', () => {
  const lines = tabbedRunLines([
    { text: 'Price\t1', bold: true },
    { text: '2', underline: true },
    { text: ',50\tUSD\n\t3.5', italic: true },
  ])
  assert.deepEqual(lines, [
    [
      { beforeDecimal: [{ text: 'Price', bold: true }], afterDecimal: [] },
      {
        beforeDecimal: [{ text: '1', bold: true }, { text: '2', underline: true }],
        afterDecimal: [{ text: ',50', italic: true }],
      },
      { beforeDecimal: [{ text: 'USD', italic: true }], afterDecimal: [] },
    ],
    [
      { beforeDecimal: [], afterDecimal: [] },
      { beforeDecimal: [{ text: '3', italic: true }], afterDecimal: [{ text: '.5', italic: true }] },
    ],
  ])
})

test('tab positioning uses field width and decimal prefix, then falls back to default intervals', () => {
  const fields = [30, 20, 20, 20, 20, 20].map((width) => ({ width, beforeDecimal: 12 }))
  const stops = [
    { position: -12 * 9525, alignment: 'left' },
    { position: 60 * 9525, alignment: 'left' },
    { position: 100 * 9525, alignment: 'center' },
    { position: 160 * 9525, alignment: 'right' },
    { position: 200 * 9525, alignment: 'decimal' },
  ]
  assert.deepEqual(tabFieldGaps(fields, stops, 32 * 9525), [0, 30, 10, 30, 28, 16])
  assert.deepEqual(tabFieldGaps([{ width: 30, beforeDecimal: 30 }, { width: 20, beforeDecimal: 20 }], [
    { position: 35 * 9525, alignment: 'right' },
  ]), [0, 0])
})

test('a trailing tab field wraps within the available width without moving earlier fields', () => {
  const fields = [{ width: 20 }, { width: 15 }, { width: 150 }]
  const gaps = [0, 10, 5]
  assert.equal(trailingTabLimit(250, fields, gaps), undefined)
  assert.deepEqual(trailingTabLimit(90, fields, gaps), { width: 40, breakBefore: false })
  assert.deepEqual(trailingTabLimit(35, fields, gaps), { width: 35, breakBefore: true })
})
