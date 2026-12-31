import test from 'node:test'
import assert from 'node:assert/strict'
import { shouldHandlePresenterKey } from './presenterKeyboard.js'

globalThis.Element = class Element {
  constructor(match = false) { this.match = match }
  closest(value) { this.selector = value; return this.match ? this : null }
}
const event = (overrides = {}) => ({ target: null, ...overrides })

test('stage shortcuts remain available', () => {
  assert.equal(shouldHandlePresenterKey(event()), true)
  assert.equal(shouldHandlePresenterKey(event({ target: new Element() })), true)
})

test('controls retain native keyboard behavior, including descendants', () => {
  const target = new Element(true)
  assert.equal(shouldHandlePresenterKey(event({ target })), false)
  for (const control of ['button', 'input', 'select', 'textarea', '[contenteditable]', '[role="slider"]']) {
    assert.ok(target.selector.includes(control))
  }
})

test('modified, composed, and already handled keys are left alone', () => {
  for (const flag of ['altKey', 'ctrlKey', 'metaKey', 'isComposing', 'defaultPrevented']) {
    assert.equal(shouldHandlePresenterKey(event({ [flag]: true })), false, flag)
  }
})
