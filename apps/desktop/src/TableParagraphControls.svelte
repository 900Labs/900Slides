<script lang="ts">
  import { EMU_PER_POINT, parseSpacingInput, spacingInputValue, tabPositionPoints } from './lib/tableParagraphLayout.js'
  import type { ParagraphStylePatch } from './lib/textBoxEditing.js'
  import type { ParagraphStyleDto, TabAlignmentDto, TabStopDto } from './lib/types'

  type SpacingField = 'lineSpacing' | 'spaceBefore' | 'spaceAfter'
  type Formatting = {
    [Key in SpacingField]: ParagraphStyleDto[Key] | 'mixed'
  } & {
    defaultTabSize: number | 'mixed' | undefined
    tabStops: TabStopDto[] | 'mixed' | undefined
  }

  interface Props {
    formatting: Formatting | undefined
    onCapture: () => void
    onPatch: (patch: ParagraphStylePatch) => void | Promise<void>
    onInsertTab: () => void
  }

  let { formatting, onCapture, onPatch, onInsertTab }: Props = $props()
  const spacingFields: { key: SpacingField; label: string }[] = [
    { key: 'lineSpacing', label: 'Line spacing' },
    { key: 'spaceBefore', label: 'Space before' },
    { key: 'spaceAfter', label: 'Space after' },
  ]
  const maxTabCoordinate = 2147483647
  const alignments: TabAlignmentDto[] = ['left', 'center', 'right', 'decimal']
  const stops = $derived(Array.isArray(formatting?.tabStops) ? formatting.tabStops : [])

  function spacingChanged(key: SpacingField, input: HTMLInputElement): void {
    const value = parseSpacingInput(input.value)
    if (value === undefined || (key === 'lineSpacing' && value &&
        ('points' in value ? value.points : value.percent) === 0)) {
      input.setCustomValidity('Enter a value up to 1584 pt or 1000%, or clear it for Auto.')
      input.reportValidity()
      return
    }
    input.setCustomValidity('')
    void onPatch({ [key]: value ?? undefined })
  }

  function pointsToEmu(input: HTMLInputElement): number | undefined {
    const value = Math.round(input.valueAsNumber * EMU_PER_POINT)
    return Number.isSafeInteger(value) && value >= -2147483648 && value <= maxTabCoordinate ? value : undefined
  }

  function intervalChanged(input: HTMLInputElement): void {
    const size = pointsToEmu(input)
    if (input.validity.badInput || (input.value !== '' && (size === undefined || size <= 0))) {
      input.setCustomValidity('Enter a positive number of points, or clear it for Auto.')
      input.reportValidity()
      return
    }
    input.setCustomValidity('')
    void onPatch({ defaultTabSize: size })
  }

  function setStops(next: TabStopDto[]): void {
    void onPatch({ tabStops: next.length ? next.sort((a, b) => a.position - b.position) : undefined })
  }

  function moveStop(index: number, input: HTMLInputElement): void {
    const position = pointsToEmu(input)
    if (position === undefined || stops.some((stop, other) => other !== index && stop.position === position)) {
      input.setCustomValidity('Enter a distinct tab position in points.')
      input.reportValidity()
      return
    }
    input.setCustomValidity('')
    setStops(stops.map((stop, other) => other === index ? { ...stop, position } : stop))
  }

  function addStop(): void {
    const interval = 36 * EMU_PER_POINT
    const used = new Set(stops.map(({ position }) => position))
    let position = interval
    while (used.has(position)) position += interval
    if (position <= maxTabCoordinate) setStops([...stops, { position, alignment: 'left' }])
  }

  function removeStop(index: number): void {
    setStops(stops.filter((_, other) => other !== index))
  }

  function alignStop(index: number, alignment: TabAlignmentDto): void {
    setStops(stops.map((stop, other) => other === index ? { ...stop, alignment } : stop))
  }

  function clearValidation(event: Event): void {
    (event.currentTarget as HTMLInputElement).setCustomValidity('')
  }
</script>

<fieldset disabled={!formatting}>
  <legend>Paragraph spacing</legend>
  <div class="spacing-fields">
    {#each spacingFields as { key, label }}
      {@const value = formatting?.[key]}
      <label>{label}
        <input type="text" value={value === 'mixed' ? '' : spacingInputValue(value)}
          placeholder={value === 'mixed' ? 'Mixed' : 'Auto'}
          aria-describedby="cell-spacing-units"
          onpointerdown={onCapture} oninput={clearValidation}
          onchange={(event) => spacingChanged(key, event.currentTarget)} />
      </label>
    {/each}
  </div>
  <p id="cell-spacing-units" class="hint">Use % or pt, such as 120% or 14 pt. Clear a value for Auto.</p>
</fieldset>

<fieldset disabled={!formatting}>
  <legend>Tab stops</legend>
  <label>Default interval (pt)
    <input type="number" step="any"
      value={typeof formatting?.defaultTabSize === 'number' ? tabPositionPoints(formatting.defaultTabSize) : ''}
      placeholder={formatting?.defaultTabSize === 'mixed' ? 'Mixed' : 'Auto'}
      onpointerdown={onCapture} oninput={clearValidation}
      onchange={(event) => intervalChanged(event.currentTarget)} />
  </label>
  {#each stops as stop, index (stop.position)}
    <div class="stop-row">
      <label>Position (pt)
        <input type="number" step="any" value={tabPositionPoints(stop.position)}
          aria-label={`Tab stop ${index + 1} position (pt)`}
          onpointerdown={onCapture} oninput={clearValidation}
          onchange={(event) => moveStop(index, event.currentTarget)} />
      </label>
      <label>Alignment
        <select value={stop.alignment} aria-label={`Tab stop ${index + 1} alignment`}
          onpointerdown={onCapture}
          onchange={(event) => alignStop(index, event.currentTarget.value as TabAlignmentDto)}>
          {#each alignments as alignment}
            <option value={alignment}>{alignment[0].toUpperCase() + alignment.slice(1)}</option>
          {/each}
        </select>
      </label>
      <button type="button" aria-label={`Remove tab stop ${index + 1}`} onclick={() => removeStop(index)}>Remove</button>
    </div>
  {/each}
  {#if formatting?.tabStops === 'mixed'}
    <p class="hint">The selected paragraphs use different tab stops.</p>
  {/if}
  <div class="actions">
    <button type="button" onpointerdown={onCapture} onclick={onInsertTab}>Insert tab</button>
    <button type="button" onclick={addStop}>Add tab stop</button>
    <button type="button" onclick={() => onPatch({ tabStops: undefined, defaultTabSize: undefined })}>Reset tabs</button>
  </div>
</fieldset>

<style>
  fieldset {
    display: grid;
    gap: 0.5rem;
    min-inline-size: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    padding: 0 0 0.4rem;
    font-weight: 600;
  }
  label {
    display: grid;
    gap: 0.2rem;
    min-width: 0;
    font-size: 0.8rem;
  }
  input,
  select {
    box-sizing: border-box;
    min-width: 0;
    width: 100%;
  }
  .spacing-fields,
  .stop-row,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: 0.35rem;
  }
  .spacing-fields label {
    flex: 1 1 4.5rem;
  }
  .stop-row label {
    flex: 1 1 3.75rem;
  }
  .hint {
    margin: 0;
    font-size: 0.78rem;
  }
</style>
