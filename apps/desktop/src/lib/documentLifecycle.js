/**
 * Resolve a destructive transition only after editor drafts reach the model.
 * Cancelled saves and rejected flushes never authorize replacement or close.
 * @param {{ flush: () => Promise<void>, isDirty: () => Promise<boolean>, recover: () => Promise<void>, decide: () => Promise<'save'|'discard'|'cancel'>, save: () => Promise<boolean> }} actions
 * @returns {Promise<'continue'|'discard'|'cancel'>}
 */
export async function confirmDocumentTransition(actions) {
  await actions.flush()
  if (!(await actions.isDirty())) return 'continue'
  await actions.recover()
  const choice = await actions.decide()
  if (choice === 'discard') return 'discard'
  if (choice === 'cancel') return 'cancel'
  return (await actions.save()) ? 'continue' : 'cancel'
}

/** @param {string | null | undefined} path */
export function documentFileName(path) {
  return path?.split(/[\\/]/).pop() || 'Untitled presentation'
}

/**
 * Retry a disk conflict only with a newly chosen destination. Each retry
 * runs through the same native guard, including aliases of the original.
 * @template T
 * @param {string} path
 * @param {(path: string) => Promise<T>} write
 * @param {(suggestion: string) => Promise<string | null>} chooseCopy
 * @returns {Promise<T | null>}
 */
export async function saveWithConflictProtection(path, write, chooseCopy) {
  const suggestion = path.replace(/\.pptx$/i, ' - Copy.pptx')
  let destination = path
  while (destination) {
    try {
      return await write(destination)
    } catch (error) {
      if (error !== 'PPTX_SAVE_CONFLICT') throw error
      const copy = await chooseCopy(suggestion)
      if (!copy) return null
      destination = copy
    }
  }
  return null
}
