import assert from 'node:assert/strict'
import test from 'node:test'

import { fitCanvasScale, slideSurfaceDimensions } from './canvasScale.js'

test('fits a 1280x720 slide in the default editor content width', () => {
  const scale = fitCanvasScale(752, 744, 12_192_000, 6_858_000)
  assert.equal(scale, 0.55)
  assert.ok(1280 * scale <= 752 - 48)
  assert.ok(720 * scale <= 744 - 48)
})

test('does not enlarge a slide when the canvas has excess space', () => {
  assert.equal(fitCanvasScale(1800, 1200, 12_192_000, 6_858_000), 1)
})

test('keeps an unscaled slide surface inside a scaled layout footprint', () => {
  const dimensions = slideSurfaceDimensions(12_192_000, 6_858_000, 0.55)

  assert.equal(dimensions.logicalWidthPx, 1280)
  assert.equal(dimensions.logicalHeightPx, 720)
  assert.equal(dimensions.footprintWidthPx, 704)
  assert.equal(dimensions.footprintHeightPx, 396.00000000000006)
  assert.equal(dimensions.surfaceScale, 0.55)
})

test('fits the entire slide alongside the notes at the default Presenter window size', () => {
  const stageWidth = 1100 - 320 - 2 * 16 - 16
  const stageHeight = 700 - 2 * 16
  const width = 12_192_000
  const height = 6_858_000
  const scale = fitCanvasScale(stageWidth, stageHeight, width, height, 0)
  const slide = slideSurfaceDimensions(width, height, scale)

  assert.equal(slide.footprintWidthPx, stageWidth)
  assert.ok(slide.footprintHeightPx <= stageHeight)
  assert.equal(slide.logicalWidthPx, 1280)
})

test('fits a tall audience slide within the smaller stage dimension', () => {
  const stageWidth = 1000
  const stageHeight = 600
  const width = 6_858_000
  const height = 12_192_000
  const scale = fitCanvasScale(stageWidth, stageHeight, width, height, 0)
  const slide = slideSurfaceDimensions(width, height, scale)

  assert.ok(slide.footprintWidthPx <= stageWidth)
  assert.equal(slide.footprintHeightPx, stageHeight)
  assert.equal(slide.logicalHeightPx, 1280)
})
