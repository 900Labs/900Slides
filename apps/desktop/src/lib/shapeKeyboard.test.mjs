import assert from 'node:assert/strict'
import test from 'node:test'
import { canDropShape, shapeKeyboardAction, shouldSelectShapeOnFocus } from './shapeKeyboard.js'

const shape = {}
const editor = {}
const event = (key, target = shape) => ({ key, target, currentTarget: shape, defaultPrevented: false, isComposing: false })

test('spaces, newlines and Escape inside text and table editors remain native input', () => {
  for (const key of [' ', 'Enter', 'Escape', 'Backspace', 'ArrowLeft']) {
    assert.equal(shapeKeyboardAction(event(key, editor), true), null)
    assert.equal(shapeKeyboardAction(event(key, editor), false), null)
  }
})

test('focused shapes still support keyboard selection and text editing', () => {
  assert.equal(shapeKeyboardAction(event(' '), true), 'select')
  assert.equal(shapeKeyboardAction(event('Enter'), true), 'edit')
  assert.equal(shapeKeyboardAction(event('Enter'), false), 'select')
  assert.equal(shapeKeyboardAction(event('Escape'), true), 'exit')
})

test('IME confirmation and already-handled keys cannot activate a shape', () => {
  assert.equal(shapeKeyboardAction({ ...event('Enter'), isComposing: true }, true), null)
  assert.equal(shapeKeyboardAction({ ...event(' '), defaultPrevented: true }, true), null)
})


test('focus selects the newly focused shape without disturbing child editors or read-only views', () => {
  const focus = { target: shape, currentTarget: shape }
  assert.equal(shouldSelectShapeOnFocus(focus, false, 1, 0), true)
  assert.equal(shouldSelectShapeOnFocus(focus, false, 1, 1), false)
  assert.equal(shouldSelectShapeOnFocus({ ...focus, target: editor }, false, 1, 0), false)
  assert.equal(shouldSelectShapeOnFocus(focus, true, 1, 0), false)
})


test('modified shape shortcuts remain available to VoiceOver and the system', () => {
  for (const key of ['Enter', ' ', 'Escape']) {
    for (const modifier of ['altKey', 'ctrlKey', 'metaKey']) {
      assert.equal(shapeKeyboardAction({ ...event(key), [modifier]: true }, true), null)
      assert.equal(shapeKeyboardAction({ ...event(key), [modifier]: true }, false), null)
    }
    assert.equal(shapeKeyboardAction({ ...event(key), ctrlKey: true, altKey: true }, true), null)
  }
})

test('a stale pointer cannot drag the title completely off slide during formatting', () => {
  const title = { x: 650000, y: 500000, width: 11000000, height: 850000 }
  assert.equal(canDropShape(title), true)
  assert.equal(canDropShape({ ...title, x: 10747339, y: -3286502 }), false)
  assert.equal(canDropShape({ ...title, x: -300000 }), true)
  assert.equal(canDropShape(title, { widthEmu: 640000, heightEmu: 760000 }), false)
})
