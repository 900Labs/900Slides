/**
 * Coalesces typing without letting an older asynchronous commit erase a newer
 * draft. A flush waits for every edit queued while it is running. Rejections
 * retain the latest draft so explicit save/navigation can retry safely.
 *
 * @template T
 * @param {{commit: (value: T) => void | Promise<void>, onChange?: (dirty: boolean) => void, delay?: number, maxWait?: number}} options
 */
export function createDraftQueue({ commit, onChange = () => {}, delay = 600, maxWait = 2000 }) {
  /** @type {Map<symbol, {key: string, value: T, separate: boolean}>} */
  const pending = new Map()
  /** @type {Map<string, symbol>} */
  const latest = new Map()
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let debounce
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let deadline
  /** @type {Promise<void> | undefined} */
  let active

  function clearTimers() {
    clearTimeout(debounce)
    clearTimeout(deadline)
    debounce = undefined
    deadline = undefined
  }

  /** @returns {Promise<void>} */
  function flush() {
    clearTimers()
    if (active) return active
    active = Promise.resolve().then(async () => {
      while (pending.size > 0) {
        const next = pending.entries().next().value
        if (!next) break
        const [slot, entry] = next
        await commit(entry.value)
        if (pending.get(slot) === entry) {
          pending.delete(slot)
          if (latest.get(entry.key) === slot) latest.delete(entry.key)
        }
        onChange(pending.size > 0)
      }
    }).finally(() => { active = undefined })
    return active
  }

  function backgroundFlush() {
    // The caller's command handler reports failures. Keep dirty state and do
    // not retry endlessly on an unavailable backend; new input or Save retries.
    void flush().catch(() => {})
  }

  return {
    /**
     * A separate edit has its own undo step. Preserve both the draft before
     * it and the separate edit when additional input arrives during a commit.
     * @param {string} key @param {T} value @param {{separate?: boolean}} [options]
     */
    set(key, value, { separate = false } = {}) {
      const previous = latest.get(key)
      const slot = previous && !separate && !pending.get(previous)?.separate ? previous : Symbol()
      latest.set(key, slot)
      pending.set(slot, { key, value, separate })
      onChange(true)
      if (active) return
      clearTimeout(debounce)
      debounce = setTimeout(backgroundFlush, delay)
      deadline ??= setTimeout(backgroundFlush, maxWait)
    },
    /** @param {string} key @returns {T | undefined} */
    peek(key) {
      const slot = latest.get(key)
      return slot === undefined ? undefined : pending.get(slot)?.value
    },
    isDirty() { return pending.size > 0 },
    flush,
    // Hosts flush before unmounting; destruction only cancels stale timers.
    dispose: clearTimers,
  }
}
