import { test } from 'node:test'
import assert from 'node:assert/strict'
import { confirmDocumentTransition, documentFileName, saveWithConflictProtection } from './documentLifecycle.js'

function actions({ dirty = true, choice = 'save', saved = true, flushError, saveError } = {}) {
  const calls = []
  return {
    calls,
    flush: async () => { calls.push('flush'); if (flushError) throw flushError },
    isDirty: async () => { calls.push('status'); return dirty },
    recover: async () => { calls.push('recover') },
    decide: async () => { calls.push('decide'); return choice },
    save: async () => { calls.push('save'); if (saveError) throw saveError; return saved },
  }
}

test('save flushes drafts and writes recovery before asking to replace work', async () => {
  const a = actions()
  assert.equal(await confirmDocumentTransition(a), 'continue')
  assert.deepEqual(a.calls, ['flush', 'status', 'recover', 'decide', 'save'])
})

test('cancelling Save As keeps the document open', async () => {
  assert.equal(await confirmDocumentTransition(actions({ saved: false })), 'cancel')
})

test('failed draft or disk save prevents replacement', async () => {
  const failedDraft = actions({ flushError: Error('edit failed') })
  await assert.rejects(confirmDocumentTransition(failedDraft), /edit failed/)
  assert.deepEqual(failedDraft.calls, ['flush'])
  await assert.rejects(confirmDocumentTransition(actions({ saveError: Error('disk full') })), /disk full/)
})

test('only explicit discard allows replacement without saving', async () => {
  for (const choice of ['discard', 'cancel']) {
    const a = actions({ choice })
    assert.equal(await confirmDocumentTransition(a), choice)
    assert.ok(!a.calls.includes('save'))
  }
})

test('clean documents still flush pending editor changes before checking status', async () => {
  const a = actions({ dirty: false })
  assert.equal(await confirmDocumentTransition(a), 'continue')
  assert.deepEqual(a.calls, ['flush', 'status'])
})

test('document names support native paths from all desktop platforms', () => {
  assert.equal(documentFileName('C:\\Lessons\\Week 1.pptx'), 'Week 1.pptx')
  assert.equal(documentFileName('/lessons/Week 1.pptx'), 'Week 1.pptx')
  assert.equal(documentFileName(null), 'Untitled presentation')
})

test('a cancelled conflict keeps the current document open during a transition', async () => {
  const a = actions()
  a.save = async () => Boolean(await saveWithConflictProtection('Lesson.pptx', async () => {
    throw 'PPTX_SAVE_CONFLICT'
  }, async () => null))
  assert.equal(await confirmDocumentTransition(a), 'cancel')
})

test('a copy is checked again and becomes the saved document only on success', async () => {
  const paths = []
  const copies = ['Folder/alias.pptx', 'Folder/My lesson.pptx']
  const saved = await saveWithConflictProtection('Folder/Lesson.PPTX', async (path) => {
    paths.push(path)
    if (path !== 'Folder/My lesson.pptx') throw 'PPTX_SAVE_CONFLICT'
    return { path, isDirty: false }
  }, async (suggestion) => {
    assert.equal(suggestion, 'Folder/Lesson - Copy.pptx')
    return copies.shift()
  })
  assert.deepEqual(paths, ['Folder/Lesson.PPTX', 'Folder/alias.pptx', 'Folder/My lesson.pptx'])
  assert.deepEqual(saved, { path: 'Folder/My lesson.pptx', isDirty: false })
})

test('ordinary save failures are reported without offering a conflicting copy', async () => {
  await assert.rejects(saveWithConflictProtection('Lesson.pptx', async () => {
    throw new Error('disk full')
  }, async () => assert.fail('unexpected conflict dialog')), /disk full/)
})
