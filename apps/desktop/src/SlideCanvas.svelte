<script lang="ts">
  import { invoke } from '@tauri-apps/api/core'
  import { onDestroy, tick, untrack } from 'svelte'
  import { createDraftQueue } from './lib/draftQueue.js'
  import { canDropShape, shapeKeyboardAction, shouldSelectShapeOnFocus } from './lib/shapeKeyboard.js'
  import type {
    AnimationDto,
    BorderEdgeDto,
    BuildEffectDto,
    ChartShapeSnapshot,
    ColorDto,
    CropDto,
    DashStyleDto,
    FillDto,
    GeometryDto,
    GeometricShapeSnapshot,
    HeadingLevelDto,
    ImageShapeSnapshot,
    MediaMap,
    MisspellingDto,
    ParagraphDto,
    ParagraphStyleDto,
    PassthroughSnapshot,
    PlaceholderDefDto,
    RectDto,
    RunDto,
    ShapeSnapshot,
    SlideSizeDto,
    SlideSnapshot,
    StyleDto,
    TransformDto,
    TableBordersDto,
    TableCellDto,
    TableShapeSnapshot,
    TextBoxSnapshot,
  } from './lib/types'
  import { codeLineState } from './lib/codeSteps'
  import {
    applyParagraphStyle as patchParagraphStyle,
    applyRunStyle as patchRunStyle,
    detectTextReplacement,
    paragraphListMarkers,
    replaceTextRange,
    tableCellParagraphs,
    textFormatState,
    textFromParagraphs,
    toggleTextFormat,
    toggleTypingFormat,
  } from './lib/textBoxEditing.js'
  import type { ParagraphStylePatch, RunFormat, RunStylePatch, TextRange, TypingFormat } from './lib/textBoxEditing.js'
  import { slideSurfaceDimensions } from './lib/canvasScale.js'
  import { layoutTabFields, spacingCss, tabbedRunLines } from './lib/tableParagraphLayout.js'
  import { linePlacementFromPoints } from './lib/shapePlacement.js'
  import { composeShapeTransform, supportsDirectResize } from './lib/shapeTransform.js'

  /** Props for the slide canvas. */
  interface Props {
    /** Slide to render. */
    slide: SlideSnapshot
    /** Deck background color. */
    background: ColorDto
    /** Installed theme fonts; no font downloads are performed. */
    bodyFont?: string
    headingFont?: string
    /** Media store, base64-encoded, used to render image shapes. */
    media?: MediaMap
    /** Callback invoked when a text box is edited. */
    onEditTextBox?: (detail: {
      slideId: string
      shapeIndex: number
      paragraphs: ParagraphDto[]
    }) => void | Promise<void>
    /** Routes native textarea undo and redo through the document history. */
    onTextHistory?: (action: 'undo' | 'redo') => void
    /** Keep cell focus while a history snapshot replaces its text. */
    lockCellEditing?: boolean
    /** Callback invoked when a table cell's text is edited. */
    onSetCellText?: (detail: {
      slideId: string
      shapeIndex: number
      row: number
      col: number
      text: string
      richText: ParagraphDto[]
    }) => void | Promise<void>
    /** Reports uncommitted edits, including commits still in flight. */
    onDraftChange?: (dirty: boolean) => void
    /** Callback invoked when a table cell gains focus. */
    onCellFocus?: (detail: { shapeIndex: number; row: number; col: number }) => void
    /** Callback invoked when a chart shape is double-clicked. */
    onEditChart?: (detail: { slideId: string; shapeIndex: number }) => void
    /** Callback invoked when a shape is clicked to select it. Pass `null` to
     *  clear the selection (click on empty canvas). */
    onSelectShape?: (detail: { shapeIndex: number | null }) => void
    /** Callback invoked when a text box enters (`index`) or leaves (`null`)
     *  text-edit mode. */
    onEditShape?: (detail: { shapeIndex: number | null }) => void
    /** Callback invoked to commit a shape's new transform after a drag/resize. */
    onUpdateShapeTransform?: (detail: { shapeIndex: number; transform: TransformDto }) => void
    /** Callback invoked when a non-text shape is right-clicked, so the host can
     *  offer an "Add comment" (shape-anchored) action. */
    onShapeContextMenu?: (detail: { shapeId: string; shapeIndex: number; x: number; y: number }) => void
    /** Callback invoked when the user right-clicks a text selection, so the host
     *  can offer a "Comment on selection" (text-range-anchored) action. The
     *  offsets are UTF-8 byte offsets into the text box's concatenated text. */
    onCommentOnSelection?: (detail: {
      shapeId: string
      shapeIndex: number
      start: number
      end: number
      x: number
      y: number
    }) => void
    /** Whether the canvas is read-only (presenter mode). */
    readonly?: boolean
    /** Current build step index for presenter playback. */
    activeBuildStep?: number
    /** Active code-step index (0-based) for stepped code highlighting. */
    codeActiveStep?: number
    /** Deck slide size (aspect ratio). Defaults to 16:9 when unset. */
    slideSize?: SlideSizeDto
    /** Display scale chosen by the editor's fit-to-window calculation. */
    scale?: number
    /** Whether the deck is rendered in high-contrast mode. */
    highContrast?: boolean
    /** Index of a shape to highlight as selected (e.g. from the accessibility
     *  panel). `null` (or omitted) draws no selection ring. */
    selectedShapeIndex?: number | null
    /** Index of a text box currently in text-edit mode (textarea visible), or
     *  `null` when none is being edited. */
    editingShapeIndex?: number | null
    /** Placeholder frames for the slide's active layout, drawn as non-editable
     *  guide outlines in the editor. Omitted or empty draws no guides. */
    placeholderGuides?: PlaceholderDefDto[]
    /** When true, clicks on the canvas background place a text box instead of
     *  deselecting. */
    creatingTextBox?: boolean
    /** Called when the user clicks the canvas background while
     *  `creatingTextBox` is true. The host creates the text box at the click
     *  coordinates. */
    onPlaceTextBox?: (event: MouseEvent) => void
    /** A geometric primitive currently awaiting click-or-drag placement. */
    creatingShapeKind?: string | null
    /** Receives a geometric placement in EMU, or null for click fallback. */
    onPlaceShape?: (placement: { frame: RectDto; rotation?: number } | null) => void
  }

  let {
    slide,
    background,
    bodyFont = 'sans-serif',
    headingFont = 'sans-serif',
    media,
    onEditTextBox,
    onTextHistory,
    lockCellEditing = false,
    onSetCellText,
    onDraftChange,
    onCellFocus,
    onEditChart,
    onSelectShape,
    onEditShape,
    onUpdateShapeTransform,
    onShapeContextMenu,
    onCommentOnSelection,
    readonly = false,
    activeBuildStep = Infinity,
    codeActiveStep = 0,
    slideSize,
    scale = 1,
    highContrast = false,
    selectedShapeIndex = null,
    editingShapeIndex = null,
    placeholderGuides,
    creatingTextBox = false,
    onPlaceTextBox,
    creatingShapeKind = null,
    onPlaceShape,
  }: Props = $props()

  /** Logical and layout dimensions for one uniformly scaled slide surface. */
  const slideSurface = $derived(
    slideSurfaceDimensions(
      slideSize?.widthEmu ?? 12_192_000,
      slideSize?.heightEmu ?? 6_858_000,
      scale,
    ),
  )
  /** Native, unscaled canvas size. Typography is laid out at this size before
   *  the whole surface is transformed, preserving its relationship to EMU
   *  geometry. */
  const canvasWidthPx = $derived(`${slideSurface.logicalWidthPx}px`)
  const canvasHeightPx = $derived(`${slideSurface.logicalHeightPx}px`)
  /** Scaled footprint keeps flex layout and scroll bounds aligned with the
   *  transformed canvas rather than its native dimensions. */
  const canvasFootprintWidthPx = $derived(`${slideSurface.footprintWidthPx}px`)
  const canvasFootprintHeightPx = $derived(`${slideSurface.footprintHeightPx}px`)
  /** Background color, forced to black when high-contrast is on. */
  const effectiveBackground = $derived<ColorDto>(
    highContrast ? { r: 0, g: 0, b: 0, a: 255 } : background,
  )
  const defaultTextColor = $derived(
    highContrast || (0.299 * background.r + 0.587 * background.g + 0.114 * background.b) < 140
      ? '#ffffff' : '#202637',
  )

  /** Current build-in state per shape index for presenter playback. */
  const shapeBuildStates = $derived<Map<number, ShapeBuildState | null>>(
    readonly && slide.animation
      ? new Map(
          slide.shapes.map((_, index) => [
            index,
            shapeBuildState(slide.animation, index, activeBuildStep),
          ]),
        )
      : new Map(),
  )

  /** Looks up the build-in state for a shape, returning undefined if none. */
  function buildStateFor(shapeIndex: number): ShapeBuildState | undefined {
    return shapeBuildStates.get(shapeIndex) ?? undefined
  }

  /** Combines an existing image rotation with the build-in transform. */
  function imageTransform(rotation: number, shapeIndex: number): string | undefined {
    const parts: string[] = []
    if (rotation) parts.push(`rotate(${rotation}deg)`)
    const buildTransform = buildStateFor(shapeIndex)?.transform
    if (buildTransform && buildTransform !== 'none') parts.push(buildTransform)
    return parts.length > 0 ? parts.join(' ') : undefined
  }

  /** Combines an existing table rotation with the build-in transform. */
  function tableTransform(rotation: number, shapeIndex: number): string | undefined {
    const parts: string[] = []
    if (rotation) parts.push(`rotate(${rotation}deg)`)
    const buildTransform = buildStateFor(shapeIndex)?.transform
    if (buildTransform && buildTransform !== 'none') parts.push(buildTransform)
    return parts.length > 0 ? parts.join(' ') : undefined
  }

  /** Applies geometric line rotation at the DOM boundary so the visible line,
   *  its hit box, and its selection affordance share one transformed surface.
   *  Other geometric primitives keep their existing local-SVG rotation. */
  function geometricContainerTransform(
    geometry: GeometryDto,
    rotation: number,
    shapeIndex: number,
  ): string | undefined {
    const buildTransform = buildStateFor(shapeIndex)?.transform
    return geometry === 'line'
      ? composeShapeTransform(rotation, buildTransform)
      : buildTransform && buildTransform !== 'none'
        ? buildTransform
        : undefined
  }

  /** Charts use the same transform model as images and tables. */
  function chartTransform(rotation: number, shapeIndex: number): string | undefined {
    return composeShapeTransform(rotation, buildStateFor(shapeIndex)?.transform)
  }

  /** EMU to CSS pixels for a 1280x720 (16:9) canvas. */
  const EMU_TO_PX = 1.0 / 9525.0

  /** Converts EMU to native (unscaled) slide CSS pixels. The canvas root is
   *  transformed as a single surface, which scales geometry and typography
   *  together. */
  function toPx(emu: number): string {
    return `${emu * EMU_TO_PX}px`
  }

  /** Converts a ColorDto to a CSS rgba string. */
  function toRgba(color: ColorDto): string {
    return `rgba(${color.r}, ${color.g}, ${color.b}, ${color.a / 255})`
  }

  /** Formats a ColorDto as an opaque `#rrggbb` hex string. */
  function toHex(color: ColorDto): string {
    const h = (n: number) => n.toString(16).padStart(2, '0')
    return `#${h(color.r)}${h(color.g)}${h(color.b)}`
  }

  /** Builds a `data:` URI for a media entry. */
  function dataUri(entry: { mime: string; bytes: string }): string {
    return `data:${entry.mime};base64,${entry.bytes}`
  }

  /** Returns the off-screen transform for a slide-in effect before activation. */
  function buildInitialTransform(effect: BuildEffectDto): string {
    switch (effect) {
      case 'slide_in_left':
        return 'translateX(-100%)'
      case 'slide_in_right':
        return 'translateX(100%)'
      case 'slide_in_top':
        return 'translateY(-100%)'
      case 'slide_in_bottom':
        return 'translateY(100%)'
      default:
        return 'none'
    }
  }

  /** Returns a CSS transition string for a build effect. */
  function buildTransition(effect: BuildEffectDto, durationMs: number): string | undefined {
    switch (effect) {
      case 'fade':
        return `opacity ${durationMs}ms ease, visibility ${durationMs}ms step-end`
      case 'slide_in_left':
      case 'slide_in_right':
      case 'slide_in_top':
      case 'slide_in_bottom':
        return `opacity ${durationMs}ms ease, transform ${durationMs}ms ease, visibility ${durationMs}ms step-end`
      case 'disappear':
        return `opacity ${durationMs}ms ease, visibility ${durationMs}ms step-end`
      case 'appear':
      default:
        return undefined
    }
  }

  interface ShapeBuildState {
    opacity: number
    visibility: 'visible' | 'hidden'
    transform: string
    transition: string | undefined
  }

  /** Computes the current build-in state for a shape at the active step. */
  function shapeBuildState(
    animation: AnimationDto | undefined,
    shapeIndex: number,
    activeStep: number,
  ): ShapeBuildState | null {
    if (!animation || animation.steps.length === 0) return null
    const activeSteps = animation.steps
      .map((step, index) => ({ ...step, index }))
      .filter((step) => step.shapeIndex === shapeIndex && step.index <= activeStep)
    const pendingSteps = animation.steps
      .map((step, index) => ({ ...step, index }))
      .filter((step) => step.shapeIndex === shapeIndex && step.index > activeStep)

    if (activeSteps.length === 0) {
      const nextStep = pendingSteps[0]
      if (!nextStep) return null
      if (nextStep.effect === 'disappear') {
        return {
          opacity: 1,
          visibility: 'visible',
          transform: 'none',
          transition: undefined,
        }
      }
      return {
        opacity: 0,
        visibility: 'hidden',
        transform: buildInitialTransform(nextStep.effect),
        transition: buildTransition(nextStep.effect, nextStep.durationMs),
      }
    }

    const lastActive = activeSteps[activeSteps.length - 1]
    if (lastActive.effect === 'disappear') {
      return {
        opacity: 0,
        visibility: 'hidden',
        transform: 'none',
        transition: buildTransition('disappear', lastActive.durationMs),
      }
    }
    return {
      opacity: 1,
      visibility: 'visible',
      transform: 'none',
      transition: buildTransition(lastActive.effect, lastActive.durationMs),
    }
  }

  /** Class name for a paragraph based on its style. */
  function paragraphClass(style: ParagraphStyleDto): string {
    const classes: string[] = []
    if (style.heading === 'h1') classes.push('heading-1')
    if (style.heading === 'h2') classes.push('heading-2')
    if (style.heading === 'h3') classes.push('heading-3')
    if (style.heading === 'h4') classes.push('heading-4')
    if (style.heading === 'h5') classes.push('heading-5')
    if (style.heading === 'h6') classes.push('heading-6')
    if (style.blockquote) classes.push('blockquote')
    if (style.codeBlock) classes.push('code-block')
    return classes.join(' ')
  }

  /** Class for a readonly paragraph, combining its base style with the active
   *  code-step highlight/dim state (line is 0-based paragraph index). */
  function readonlyParagraphClass(style: ParagraphStyleDto, lineIndex: number): string {
    const base = paragraphClass(style)
    if (!style.codeBlock) return base
    const ranges = style.codeStepRanges
    if (!ranges || ranges.trim() === '') return base
    const state = codeLineState(ranges, codeActiveStep, lineIndex + 1)
    const stepClass = state === 'active' ? 'code-step-active' : state === 'dimmed' ? 'code-step-dimmed' : ''
    return [base, stepClass].filter(Boolean).join(' ')
  }

  /** Class name for a run based on its style. */
  function runClass(run: RunDto): string {
    const classes: string[] = []
    if (run.bold) classes.push('bold')
    if (run.italic) classes.push('italic')
    if (run.underline) classes.push('underline')
    if (run.strikethrough) classes.push('strikethrough')
    if (run.verticalAlign === 'superscript') classes.push('superscript')
    if (run.verticalAlign === 'subscript') classes.push('subscript')
    if (run.code) classes.push('code')
    return classes.join(' ')
  }

  /** Core font sizes are EMU, independent of the UI font and canvas zoom. */
  function runFontSize(run: RunDto): string | undefined {
    if (!run.fontSize || !Number.isFinite(run.fontSize) || run.fontSize <= 0) return undefined
    const shift = run.verticalAlign === 'baseline' ? 1 : 0.7
    return `${run.fontSize * EMU_TO_PX * shift}px`
  }

  function runColor(run: RunDto): string | undefined {
    return highContrast ? '#ffffff' : run.color ? toRgba(run.color) : undefined
  }

  /** Missing installed fonts use the same fallback during and after editing. */
  function fontStack(family: string, code = false): string {
    const fallback = code ? 'monospace' : 'sans-serif'
    const name = family.trim()
    if (!name) return fallback
    if (['serif', 'sans-serif', 'monospace', 'system-ui'].includes(name)) return name
    return `${JSON.stringify(name)}, ${fallback}`
  }

  function paragraphFont(paragraph: ParagraphDto): string {
    return fontStack(
      paragraph.style.codeBlock ? 'Courier New' : paragraph.style.heading ? headingFont : bodyFont,
      paragraph.style.codeBlock,
    )
  }

  function runFont(run: RunDto, paragraph: ParagraphDto): string | undefined {
    if (!run.fontFamily && !run.code) return undefined
    return fontStack(run.fontFamily ?? 'Courier New', run.code || paragraph.style.codeBlock)
  }

  /** Use uniform font styling while a native textarea owns the selection. */
  function editorTypography(paragraphs: ParagraphDto[], cellAlign?: TableCellDto['align']) {
    const paragraph = paragraphs[0]
    const formatting = textFormatState(paragraphs)
    const headingScale: Record<string, number> = { h1: 2, h2: 1.5, h3: 1.25, h4: 1.1, h5: 1, h6: 0.9 }
    const defaultSize = (cellAlign ? 11 * 96 / 72 : 24) * (headingScale[paragraph?.style.heading ?? ''] ?? 1)
    const size = typeof formatting.fontSize === 'number' && Number.isFinite(formatting.fontSize) && formatting.fontSize > 0
      ? formatting.fontSize * EMU_TO_PX : defaultSize
    const runs = paragraphs.flatMap(({ runs }) => runs).filter(({ text }) => /[^\n]/.test(text))
    const uniformCode = runs.length > 0 && runs.every(({ code }) => code)
    const explicitFont = formatting.fontFamily !== 'mixed' ? formatting.fontFamily : undefined
    const font = explicitFont || uniformCode
      ? fontStack(explicitFont ?? 'Courier New', uniformCode)
      : paragraph ? paragraphFont(paragraph) : fontStack(bodyFont)
    const bold = runs.length > 0 && paragraphs.every(({ style, runs }) =>
      style.heading || runs.every((item) => item.bold || !/[^\n]/.test(item.text)))
    const italic = runs.length > 0 && paragraphs.every(({ style, runs }) =>
      style.blockquote || runs.every((item) => item.italic || !/[^\n]/.test(item.text)))
    const color = formatting.color && formatting.color !== 'mixed' ? toRgba(formatting.color) : undefined
    const firstAlign = paragraph?.style.alignment ?? cellAlign
    const alignment = cellAlign
      ? paragraphs.every(({ style }) => (style.alignment ?? cellAlign) === firstAlign) ? firstAlign : cellAlign
      : formatting.alignment === 'mixed' ? 'left' : formatting.alignment
    const indent = paragraphIndent(formatting.indentLevel === 'mixed' ? 0 : formatting.indentLevel)
    const markerLength = paragraphListMarkers(paragraphs).reduce((max, marker) => Math.max(max, marker.length), 0)
    const markerWidth = markerLength > 0 ? `${markerLength + 0.75}ch` : '0px'
    const padding = cellAlign ? '' : `padding-left: calc(0.25rem + ${indent} + ${markerWidth});`
    const decorationLines = [
      formatting.underline === true ? 'underline' : '',
      formatting.strikethrough === true ? 'line-through' : '',
    ].filter(Boolean).join(' ')
    const decoration = cellAlign ? `text-decoration: ${decorationLines || 'none'};` : ''
    const lineSpacing = cellAlign && formatting.lineSpacing !== 'mixed' ? spacingCss(formatting.lineSpacing, true) : undefined
    const lineHeight = lineSpacing === undefined ? '' : `line-height: ${lineSpacing};`
    const tabInterval = cellAlign && typeof formatting.defaultTabSize === 'number' && formatting.defaultTabSize > 0
      ? `tab-size: ${toPx(formatting.defaultTabSize)};` : ''

    return {
      style: `font-size: ${size}px; font-family: ${font}; font-weight: ${bold ? 'bold' : 'normal'}; font-style: ${italic ? 'italic' : 'normal'}; text-align: ${alignment}; ${padding} ${decoration} ${lineHeight} ${tabInterval}`,
      color: highContrast ? undefined : color,
    }
  }

  function paragraphIndent(level: number): string {
    return toPx((level ?? 0) * 360_000)
  }

  type CellAddress = { row: number; col: number }
  type Draft =
    | { kind: 'text'; slideId: string; shapeIndex: number; text: string; paragraphs: ParagraphDto[] }
    | { kind: 'cell'; slideId: string; shapeIndex: number; row: number; col: number; text: string; richText: ParagraphDto[] }

  /** Makes the queue's pending values visible to Svelte without binding the
   *  textarea to snapshots returned by an older asynchronous request. */
  let draftRevision = $state(0)
  let cellTextarea = $state<HTMLTextAreaElement | null>(null)
  let textSelection = $state<{ textarea: HTMLTextAreaElement; text: string; range: TextRange } | null>(null)
  let typingFormat = $state<{ textarea: HTMLTextAreaElement; caret: number; style: TypingFormat } | null>(null)
  let compositionValue = $state<{ textarea: HTMLTextAreaElement; text: string } | null>(null)
  type InputCapture = {
    textarea: HTMLTextAreaElement
    paragraphs: ParagraphDto[]
    range: TextRange & { inputType: string }
    typingFormat?: TypingFormat
  }
  let beforeEdit: InputCapture | undefined
  let compositionEdit: InputCapture | undefined

  const drafts = createDraftQueue<Draft>({
    commit: async (draft) => {
      if (draft.kind === 'text') await onEditTextBox?.(draft)
      else await onSetCellText?.(draft)
    },
    onChange: (dirty) => {
      draftRevision += 1
      onDraftChange?.(dirty || compositionValue !== null)
    },
  })
  onDestroy(() => {
    cancelDrag()
    drafts.dispose()
    for (const timer of spellTimers.values()) clearTimeout(timer)
    spellTokens.clear()
  })

  /** Await before commands that save, navigate, or replace the document. */
  export async function flushEdits(): Promise<void> {
    if (compositionEdit && compositionValue) {
      finishComposition(compositionEdit.textarea, Number(compositionEdit.textarea.dataset.shapeIndex))
    }
    await drafts.flush()
  }

  function draftKey(shapeIndex: number, row?: number, col?: number): string {
    return `${slide.id}:${shapeIndex}:${row ?? 'text'}:${col ?? ''}`
  }

  function textBoxParagraphs(shapeIndex: number, paragraphs: ParagraphDto[]): ParagraphDto[] {
    void draftRevision
    const pending = drafts.peek(draftKey(shapeIndex))
    return pending?.kind === 'text' ? pending.paragraphs : paragraphs
  }

  function textBoxValue(shapeIndex: number, paragraphs: ParagraphDto[]): string {
    if (compositionValue?.textarea === editBoxTextarea && shapeIndex === editingShapeIndex) {
      return compositionValue.text
    }
    void draftRevision
    const pending = drafts.peek(draftKey(shapeIndex))
    return pending?.kind === 'text' ? pending.text : textFromParagraphs(paragraphs)
  }

  function cellAddress(textarea: HTMLTextAreaElement): CellAddress | undefined {
    const { row, col } = textarea.dataset
    return row === undefined || col === undefined ? undefined : { row: Number(row), col: Number(col) }
  }

  function cellParagraphs(shapeIndex: number, row: number, col: number, cell: TableCellDto, isHeader: boolean): ParagraphDto[] {
    void draftRevision
    const draft = drafts.peek(draftKey(shapeIndex, row, col))
    return draft?.kind === 'cell' ? draft.richText : tableCellParagraphs(cell, isHeader)
  }

  function editingValue(textarea: HTMLTextAreaElement | null, paragraphs: ParagraphDto[]): string {
    return compositionValue && compositionValue.textarea === textarea
      ? compositionValue.text
      : textFromParagraphs(paragraphs)
  }

  function currentParagraphs(shapeIndex: number, address?: CellAddress): ParagraphDto[] | undefined {
    const shape = slide.shapes[shapeIndex]
    if (address && shape?.kind === 'table') {
      const table = shape.value as TableShapeSnapshot
      const { row, col } = address
      const cell = table.rows[row]?.cells[col]
      return cell ? cellParagraphs(shapeIndex, row, col, cell, table.headerRow && row === 0) : undefined
    }
    return shape?.kind === 'text_box' ? textBoxParagraphs(shapeIndex, (shape.value as TextBoxSnapshot).paragraphs) : undefined
  }

  function writeTextDraft(shapeIndex: number, paragraphs: ParagraphDto[], address?: CellAddress, separate = false): void {
    const detail = { slideId: slide.id, shapeIndex, text: textFromParagraphs(paragraphs) }
    const draft: Draft = address
      ? { kind: 'cell', ...detail, ...address, richText: paragraphs }
      : { kind: 'text', ...detail, paragraphs }
    drafts.set(draftKey(shapeIndex, address?.row, address?.col), draft, { separate })
  }

  function textareaRange(textarea: HTMLTextAreaElement): TextRange {
    return { start: textarea.selectionStart, end: textarea.selectionEnd }
  }

  function retainedTypingFormat(textarea: HTMLTextAreaElement, range: TextRange): TypingFormat | undefined {
    if (typingFormat?.textarea === textarea && range.start === range.end && range.start === typingFormat.caret) {
      return typingFormat.style
    }
  }

  function updateTextSelection(textarea: HTMLTextAreaElement, preserveTyping = false): void {
    const range = textareaRange(textarea)
    if (typingFormat?.textarea === textarea && !preserveTyping && !retainedTypingFormat(textarea, range)) {
      typingFormat = null
    }
    if (textSelection?.textarea === textarea && textSelection.text === textarea.value &&
        textSelection.range.start === range.start && textSelection.range.end === range.end) return
    textSelection = { textarea, text: textarea.value, range }
  }

  function formattingTextarea(shapeIndex: number): HTMLTextAreaElement | null {
    if (slide.shapes[shapeIndex]?.kind === 'table') return cellTextarea
    return shapeIndex === editingShapeIndex ? editBoxTextarea : null
  }

  /** Capture the native range before focus moves to an inspector control. */
  export function captureTextSelection(shapeIndex: number): void {
    const textarea = formattingTextarea(shapeIndex)
    if (textarea && document.activeElement === textarea && textarea.dataset.slideId === slide.id &&
        Number(textarea.dataset.shapeIndex) === shapeIndex &&
        compositionEdit?.textarea !== textarea) updateTextSelection(textarea)
  }

  function formattingTarget(shapeIndex: number) {
    const textarea = formattingTextarea(shapeIndex)
    const address = textarea ? cellAddress(textarea) : undefined
    const paragraphs = currentParagraphs(shapeIndex, address)
    if (!paragraphs) return undefined
    if (!textarea && shapeIndex !== editingShapeIndex) return { paragraphs, textarea, range: undefined, address }
    if (!textarea || textarea.dataset.slideId !== slide.id || Number(textarea.dataset.shapeIndex) !== shapeIndex ||
        compositionValue?.textarea === textarea || textSelection?.textarea !== textarea) return undefined
    if (textSelection.text !== textFromParagraphs(paragraphs)) return undefined
    return { paragraphs, textarea, range: textSelection.range, address }
  }

  export function getTextFormatState(shapeIndex: number) {
    const target = formattingTarget(shapeIndex)
    if (!target) return undefined
    const { paragraphs, textarea, range } = target
    return textFormatState(paragraphs, range, textarea && range ? retainedTypingFormat(textarea, range) : undefined)
  }

  async function commitTextFormat(shapeIndex: number, original: ParagraphDto[], edited: ParagraphDto[], address?: CellAddress): Promise<void> {
    if (edited === original) return
    writeTextDraft(shapeIndex, edited, address, true)
    await drafts.flush()
  }

  export async function applyTextFormat(shapeIndex: number, format: RunFormat): Promise<void> {
    captureTextSelection(shapeIndex)
    const target = formattingTarget(shapeIndex)
    if (!target || !(target.address ? onSetCellText : onEditTextBox) ||
        (target.textarea && compositionEdit?.textarea === target.textarea)) return
    const { paragraphs, textarea, range } = target
    if (textarea && range && range.start === range.end) {
      const style = toggleTypingFormat(paragraphs, range, format, retainedTypingFormat(textarea, range))
      typingFormat = { textarea, caret: range.start, style }
      return
    }
    await commitTextFormat(shapeIndex, paragraphs, toggleTextFormat(paragraphs, range, format), target.address)
  }

  export async function applyRunStyle(shapeIndex: number, patch: RunStylePatch): Promise<void> {
    captureTextSelection(shapeIndex)
    const target = formattingTarget(shapeIndex)
    if (!target || !(target.address ? onSetCellText : onEditTextBox) ||
        (target.textarea && compositionEdit?.textarea === target.textarea)) return
    const { paragraphs, textarea, range } = target
    if (textarea && range && range.start === range.end) {
      typingFormat = { textarea, caret: range.start, style: { ...retainedTypingFormat(textarea, range), ...patch } }
      return
    }
    await commitTextFormat(shapeIndex, paragraphs, patchRunStyle(paragraphs, range, patch), target.address)
  }

  export async function applyParagraphStyle(shapeIndex: number, patch: ParagraphStylePatch): Promise<void> {
    captureTextSelection(shapeIndex)
    const target = formattingTarget(shapeIndex)
    if (!target || !(target.address ? onSetCellText : onEditTextBox) ||
        (target.textarea && compositionEdit?.textarea === target.textarea)) return
    const { paragraphs, range } = target
    await commitTextFormat(shapeIndex, paragraphs, patchParagraphStyle(paragraphs, range, patch), target.address)
  }

  /** Insert a literal tab without taking over the Tab key used for navigation. */
  export function insertCellTab(shapeIndex: number): void {
    captureTextSelection(shapeIndex)
    const target = formattingTarget(shapeIndex)
    if (!target?.address || !target.textarea || !target.range || lockCellEditing ||
        compositionEdit?.textarea === target.textarea) return
    const { paragraphs, textarea, range } = target
    const capture = {
      textarea, paragraphs, range: { ...range, inputType: 'insertText' },
      typingFormat: retainedTypingFormat(textarea, range),
    }
    textarea.setRangeText('\t', range.start, range.end, 'end')
    queueTextEdit(textarea, shapeIndex, capture)
    textarea.focus()
    textarea.setSelectionRange(range.start + 1, range.start + 1)
    updateTextSelection(textarea, true)
  }

  /** Reconcile against the pre-input runs, including edits still in flight. */
  function queueTextEdit(textarea: HTMLTextAreaElement, shapeIndex: number, capture?: InputCapture): void {
    const address = cellAddress(textarea)
    const current = currentParagraphs(shapeIndex, address)
    if (!(address ? onSetCellText : onEditTextBox) || !current || textarea.dataset.slideId !== slide.id) return
    const original = capture?.paragraphs ?? current
    const oldText = textFromParagraphs(original)
    const change = detectTextReplacement(oldText, textarea.value, capture?.range, textarea.selectionEnd)
    const paragraphs = change ? replaceTextRange(original, change, capture?.typingFormat) : original
    const currentText = original === current ? oldText : textFromParagraphs(current)
    if (paragraphs !== current && (currentText !== textarea.value || JSON.stringify(paragraphs) !== JSON.stringify(current))) {
      writeTextDraft(shapeIndex, paragraphs, address)
    }
    if (capture?.typingFormat && change) {
      typingFormat = { textarea, caret: textarea.selectionEnd, style: capture.typingFormat }
    }
    updateTextSelection(textarea, compositionEdit?.textarea === textarea)
  }

  /** Blur starts an immediate flush; explicit document actions await flushEdits. */
  function handleBlur(event: FocusEvent, shapeIndex: number): void {
    const textarea = event.target as HTMLTextAreaElement
    if (compositionEdit?.textarea === textarea) finishComposition(textarea, shapeIndex)
    else if (!cellAddress(textarea)) queueTextEdit(textarea, shapeIndex)
    void flushEdits().catch(() => {})
  }

  /** Dash pattern in EMU for a given dash style, matching slides-render. */
  function dashArray(dash: DashStyleDto): string | undefined {
    switch (dash) {
      case 'dash':
        return '300000,150000'
      case 'dot':
        return '60000,60000'
      case 'dash_dot':
        return '300000,150000,60000,150000'
      default:
        return undefined
    }
  }

  /** Builds the `fill`, `stroke`, and `stroke-dasharray` attributes for a style. */
  function styleAttributes(style: StyleDto): string {
    let attrs = ''
    const fill = style.fill as FillDto | undefined
    if (fill && fill.solid) {
      attrs += ` fill="${toHex(fill.solid)}"`
      if (fill.solid.a < 255) attrs += ` fill-opacity="${fill.solid.a / 255}"`
    } else {
      attrs += ' fill="none"'
    }
    if (style.outline) {
      attrs += ` stroke="${toHex(style.outline.color)}" stroke-width="${style.outline.widthEmu}"`
      const dash = dashArray(style.outline.dash)
      if (dash) attrs += ` stroke-dasharray="${dash}"`
    }
    return attrs
  }

  /** Returns the transform attribute for a non-zero rotation around the frame center. */
  function rotateAttr(rotation: number, frameWidth: number, frameHeight: number): string {
    if (!rotation) return ''
    return ` transform="rotate(${rotation},${frameWidth / 2},${frameHeight / 2})"`
  }

  /** Builds the SVG path for a block arrow filling the frame, matching slides-render. */
  function arrowPath(w: number, h: number): string {
    const shaftTop = h / 3
    const shaftBot = (2 * h) / 3
    const headBase = (2 * w) / 3
    const tip = w
    const mid = h / 2
    return `M 0,${shaftTop} L ${headBase},${shaftTop} L ${headBase},0 L ${tip},${mid} L ${headBase},${h} L ${headBase},${shaftBot} L 0,${shaftBot} Z`
  }

  /** Builds the SVG path for a right-arrow callout, matching slides-render. */
  function rightArrowCalloutPath(w: number, h: number): string {
    const bodyRight = (2 * w) / 3
    const tip = w
    const mid = h / 2
    const q1 = h / 4
    const q3 = (3 * h) / 4
    return `M 0,0 L ${bodyRight},0 L ${bodyRight},${q1} L ${tip},${mid} L ${bodyRight},${q3} L ${bodyRight},${h} L 0,${h} Z`
  }

  /** Builds the SVG path for a five-pointed star, matching slides-render. */
  function star5Path(w: number, h: number): string {
    const cx = w / 2
    const cy = h / 2
    const outer = Math.min(w, h) / 2
    const inner = outer * 0.3819660112501051
    let d = 'M'
    for (let i = 0; i < 10; i += 1) {
      const angle = ((-90 + i * 36) * Math.PI) / 180
      const radius = i % 2 === 0 ? outer : inner
      const px = cx + radius * Math.cos(angle)
      const py = cy + radius * Math.sin(angle)
      d += ` ${px},${py}`
    }
    return `${d} Z`
  }

  /** Builds the inner SVG element for a geometry, sized to its frame in EMU. */
  function geometryMarkup(
    geometry: GeometryDto,
    style: StyleDto,
    frameWidth: number,
    frameHeight: number,
    rotation: number,
  ): string {
    const attrs = styleAttributes(style)
    const rotate = rotateAttr(rotation, frameWidth, frameHeight)
    let shape = ''
    if (geometry === 'rectangle') {
      shape = `<rect x="0" y="0" width="${frameWidth}" height="${frameHeight}"${attrs}${rotate}/>`
    } else if (geometry === 'ellipse') {
      shape = `<ellipse cx="${frameWidth / 2}" cy="${frameHeight / 2}" rx="${frameWidth / 2}" ry="${frameHeight / 2}"${attrs}${rotate}/>`
    } else if (geometry === 'triangle') {
      shape = `<polygon points="0,${frameHeight} ${frameWidth},${frameHeight} ${frameWidth / 2},0"${attrs}${rotate}/>`
    } else if (geometry === 'line') {
      shape = `<line x1="0" y1="${frameHeight / 2}" x2="${frameWidth}" y2="${frameHeight / 2}"${attrs}${rotate}/>`
    } else if (geometry === 'arrow') {
      shape = `<path d="${arrowPath(frameWidth, frameHeight)}"${attrs}${rotate}/>`
    } else if (geometry === 'right_arrow_callout') {
      shape = `<path d="${rightArrowCalloutPath(frameWidth, frameHeight)}"${attrs}${rotate}/>`
    } else if (geometry === 'star5') {
      shape = `<path d="${star5Path(frameWidth, frameHeight)}"${attrs}${rotate}/>`
    } else if (typeof geometry === 'object' && 'rounded_rectangle' in geometry) {
      const radius = geometry.rounded_rectangle.radius
      shape = `<rect x="0" y="0" width="${frameWidth}" height="${frameHeight}" rx="${radius}" ry="${radius}"${attrs}${rotate}/>`
    }
    return shape
  }

  /** Builds a complete `<svg>` document for a geometric shape. */
  function geometricSvg(shape: GeometricShapeSnapshot, rotation = shape.transform.rotation): string {
    const { frame } = shape.transform
    const inner = geometryMarkup(
      shape.geometry,
      shape.style,
      frame.width,
      frame.height,
      rotation,
    )
    let filterOpen = ''
    let filterClose = ''
    if (shape.style.shadow) {
      const s = shape.style.shadow
      filterOpen = `<defs><filter id="sh" x="-50%" y="-50%" width="200%" height="200%"><feDropShadow dx="${s.offsetX}" dy="${s.offsetY}" stdDeviation="${s.blur}" flood-color="${toHex(s.color)}" flood-opacity="${s.opacity}"/></filter></defs>`
      filterOpen += `<g filter="url(#sh)">`
      filterClose = `</g>`
    }
    return `<svg viewBox="0 0 ${frame.width} ${frame.height}" xmlns="http://www.w3.org/2000/svg" preserveAspectRatio="none">${filterOpen}${inner}${filterClose}</svg>`
  }

  /** Inner image style: fills the frame, or reveals only the cropped region. */
  function imageInnerStyle(crop: CropDto | undefined): string {
    if (!crop) {
      return 'width:100%;height:100%;object-fit:fill;'
    }
    const visW = Math.max(1e-6, 1 - crop.left - crop.right)
    const visH = Math.max(1e-6, 1 - crop.top - crop.bottom)
    const scaledW = 100 / visW
    const scaledH = 100 / visH
    const offsetX = crop.left * scaledW
    const offsetY = crop.top * scaledH
    return `position:absolute;width:${scaledW}%;height:${scaledH}%;left:-${offsetX}%;top:-${offsetY}%;object-fit:fill;`
  }

  /** Background color for a cell: cell fill, header default, or transparent. */
  function cellBackground(cell: TableCellDto, isHeader: boolean): string {
    if (cell.fill && cell.fill.solid) return toHex(cell.fill.solid)
    if (isHeader) return '#d9e1f2'
    return 'transparent'
  }

  /** Maps a dash style to a CSS border-style keyword. */
  function dashToCss(dash: DashStyleDto): string {
    switch (dash) {
      case 'dash':
        return 'dashed'
      case 'dot':
        return 'dotted'
      case 'dash_dot':
        return 'dashed'
      default:
        return 'solid'
    }
  }

  /** CSS shorthand for a single border edge. */
  function edgeBorder(edge: BorderEdgeDto): string {
    return `${edge.widthEmu * EMU_TO_PX}px ${dashToCss(edge.dash)} ${toHex(edge.color)}`
  }

  /** CSS `border` declaration for a cell, honoring per-cell or default borders. */
  function cellBorders(cell: TableCellDto, defaults: TableBordersDto): string {
    const borders = cell.borders ?? defaults
    return [
      `border-top:${borders.top ? edgeBorder(borders.top) : 'none'}`,
      `border-bottom:${borders.bottom ? edgeBorder(borders.bottom) : 'none'}`,
      `border-left:${borders.left ? edgeBorder(borders.left) : 'none'}`,
      `border-right:${borders.right ? edgeBorder(borders.right) : 'none'}`,
    ].join(';')
  }

  /** Cumulative column left edges, in EMU, starting at 0. */
  function columnOffsets(widths: number[]): number[] {
    const offsets: number[] = []
    let acc = 0
    for (const w of widths) {
      offsets.push(acc)
      acc += w
    }
    return offsets
  }

  /** Cumulative row top edges, in EMU, starting at 0. */
  function rowOffsets(rows: { height: number }[]): number[] {
    const offsets: number[] = []
    let acc = 0
    for (const row of rows) {
      offsets.push(acc)
      acc += row.height
    }
    return offsets
  }

  /** Cache for rendered chart SVGs, keyed by a stable shape key. */
  const chartSvgCache = new Map<string, string>()

  // --- Spell-check (Wave 6, component 2) -------------------------------------
  // Squiggles are rendered in a transparent overlay positioned exactly behind
  // the textarea; the textarea itself stays fully editable. Spell-check runs
  // via async invoke on a debounce so it never blocks typing.

  /** Last spell-check result per shape, paired with the exact text it covers. */
  let spellChecked = $state<Record<number, { text: string; errors: MisspellingDto[] }>>({})
  /** Per-shape debounce timers and tokens (cancel stale checks on new input). */
  const spellTimers = new Map<number, ReturnType<typeof setTimeout>>()
  const spellTokens = new Map<number, number>()
  /** Spell-check debounce window in milliseconds. */
  const SPELL_DEBOUNCE_MS = 350
  /** Maximum suggestions requested per word. */
  const SPELL_MAX_SUGGESTIONS = 5

  /** Open spell-check context menu state (null when closed). */
  let spellMenu = $state<{
    word: string
    start: number
    end: number
    x: number
    y: number
    suggestions: string[]
  } | null>(null)
  /** Textbox the open menu targets (kept outside reactive state on purpose). */
  let spellMenuTextarea: HTMLTextAreaElement | null = null
  let spellMenuShapeIndex = 0

  /** Open "comment on selection" menu state (null when closed). */
  let commentMenu = $state<{
    shapeId: string
    shapeIndex: number
    start: number
    end: number
    x: number
    y: number
  } | null>(null)

  /** Tracks the rendered slide so per-shape spell state resets on slide change. */
  let lastSlideId = ''
  /** Root canvas element, used to keep the squiggle overlay scroll in sync. */
  let canvasEl: HTMLElement

  $effect(() => {
    if (slide.id === lastSlideId) return
    lastSlideId = slide.id
    spellChecked = {}
    spellMenu = null
    spellMenuTextarea = null
    // Seed an initial check for every text box so squiggles appear on load.
    for (let index = 0; index < slide.shapes.length; index += 1) {
      const shape = slide.shapes[index]
      if (shape.kind === 'text_box') {
        const tb = shape.value as TextBoxSnapshot
        scheduleSpellCheck(index, textFromParagraphs(tb.paragraphs))
      }
    }
  })

  // Re-applies each textarea's scroll offset to its squiggle overlay after the
  // overlay content is re-rendered (which resets scrollTop to 0).
  $effect(() => {
    void spellChecked
    void draftRevision
    void compositionValue
    void slide.shapes
    if (!canvasEl) return
    for (const overlay of Array.from(canvasEl.querySelectorAll<HTMLElement>('.text-box-overlay'))) {
      const textarea = overlay.parentElement?.querySelector('textarea')
      if (textarea instanceof HTMLTextAreaElement) {
        overlay.scrollTop = textarea.scrollTop
        overlay.scrollLeft = textarea.scrollLeft
      }
    }
  })

  /** Maps a UTF-8 byte offset (as returned by the checker) to a JS string index. */
  function byteOffsetToChar(text: string, byteOffset: number): number {
    if (byteOffset <= 0) return 0
    const encoder = new TextEncoder()
    let bytes = 0
    let i = 0
    while (i < text.length) {
      if (bytes >= byteOffset) return i
      const cp = text.codePointAt(i) as number
      bytes += encoder.encode(String.fromCodePoint(cp)).length
      i += cp > 0xffff ? 2 : 1
    }
    return text.length
  }

  /** Maps a JS string index to a UTF-8 byte offset (for comment text ranges). */
  function charOffsetToByte(text: string, charIndex: number): number {
    return new TextEncoder().encode(text.slice(0, Math.max(0, charIndex))).length
  }

  /** Escapes the HTML-significant characters in a string. */
  function escapeHtml(s: string): string {
    return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  }

  /** Misspelled words carry their offsets into the textarea for hit-testing. */
  function overlayMarkup(text: string, spans: TextRange[], start: number, end: number): string {
    let html = ''
    let pos = start
    for (const span of spans) {
      if (span.start < pos || span.start === span.end || span.end > end) continue
      html += escapeHtml(text.slice(pos, span.start))
      const word = text.slice(span.start, span.end)
      html += `<span class="misspelled" data-start="${span.start}" data-end="${span.end}">${escapeHtml(word)}</span>`
      pos = span.end
    }
    html += escapeHtml(text.slice(pos, end))
    return html
  }

  /** List markers sit in the gutter outside the native text and its offsets. */
  function textBoxOverlay(shapeIndex: number, paragraphs: ParagraphDto[]) {
    const text = textBoxValue(shapeIndex, paragraphs)
    const checked = spellChecked[shapeIndex]
    const errors = checked && checked.text === text ? checked.errors : []
    const spans = errors.map(({ byteStart, byteEnd }) => ({
      start: byteOffsetToChar(text, byteStart), end: byteOffsetToChar(text, byteEnd),
    })).sort((a, b) => a.start - b.start)
    if (text !== textFromParagraphs(paragraphs)) {
      return [{ marker: '', html: overlayMarkup(text, spans, 0, text.length) }]
    }
    const markers = paragraphListMarkers(paragraphs)
    let start = 0
    return paragraphs.map((paragraph, index) => {
      const end = start + paragraph.runs.reduce((length, run) => length + run.text.length, 0)
      const html = overlayMarkup(text, spans, start, end)
      start = end + 1
      return { marker: markers[index], html }
    })
  }

  /** Schedules a debounced spell-check for a text box. */
  function scheduleSpellCheck(shapeIndex: number, text: string): void {
    const prev = spellTimers.get(shapeIndex)
    if (prev !== undefined) clearTimeout(prev)
    const token = (spellTokens.get(shapeIndex) ?? 0) + 1
    spellTokens.set(shapeIndex, token)
    const timer = setTimeout(async () => {
      if (spellTokens.get(shapeIndex) !== token) return
      try {
        const errors = await invoke<MisspellingDto[]>('spell_check', { text })
        if (spellTokens.get(shapeIndex) !== token) return
        spellChecked = { ...spellChecked, [shapeIndex]: { text, errors } }
      } catch {
        // Never block editing on a spell-check failure.
      }
    }, SPELL_DEBOUNCE_MS)
    spellTimers.set(shapeIndex, timer)
  }

  function captureInput(textarea: HTMLTextAreaElement, shapeIndex: number, inputType: string): InputCapture | undefined {
    const paragraphs = currentParagraphs(shapeIndex, cellAddress(textarea))
    if (!paragraphs) return undefined
    const range = textareaRange(textarea)
    return { textarea, paragraphs, range: { ...range, inputType }, typingFormat: retainedTypingFormat(textarea, range) }
  }

  function handleBeforeInput(event: InputEvent, shapeIndex: number): void {
    if ((event.inputType === 'historyUndo' || event.inputType === 'historyRedo') && event.cancelable && onTextHistory) {
      event.preventDefault()
      onTextHistory(event.inputType === 'historyUndo' ? 'undo' : 'redo')
      return
    }
    if (compositionEdit || event.isComposing) return
    beforeEdit = captureInput(event.currentTarget as HTMLTextAreaElement, shapeIndex, event.inputType)
  }

  function startComposition(event: CompositionEvent, shapeIndex: number): void {
    const textarea = event.currentTarget as HTMLTextAreaElement
    beforeEdit = undefined
    compositionEdit = captureInput(textarea, shapeIndex, 'insertCompositionText')
  }

  function finishComposition(textarea: HTMLTextAreaElement, shapeIndex: number): void {
    const capture = compositionEdit?.textarea === textarea ? compositionEdit : undefined
    if (!capture) return
    queueTextEdit(textarea, shapeIndex, capture)
    compositionEdit = undefined
    compositionValue = null
    onDraftChange?.(drafts.isDirty())
    if (!cellAddress(textarea)) scheduleSpellCheck(shapeIndex, textarea.value)
  }

  function handleInput(event: Event, shapeIndex: number): void {
    const textarea = event.currentTarget as HTMLTextAreaElement
    if (compositionEdit?.textarea === textarea) {
      compositionValue = { textarea, text: textarea.value }
      onDraftChange?.(true)
      syncScroll(event)
      return
    }
    const capture = beforeEdit?.textarea === textarea ? beforeEdit : undefined
    beforeEdit = undefined
    queueTextEdit(textarea, shapeIndex, capture)
    syncScroll(event)
    if (!cellAddress(textarea)) scheduleSpellCheck(shapeIndex, textarea.value)
  }

  /** Mirrors the textarea scroll position onto the squiggle overlay. */
  function syncScroll(event: Event): void {
    const textarea = event.currentTarget as HTMLTextAreaElement
    const overlay = textarea.parentElement?.querySelector('.text-box-overlay') as HTMLElement | null
    if (overlay) {
      overlay.scrollTop = textarea.scrollTop
      overlay.scrollLeft = textarea.scrollLeft
    }
  }

  /** Hit-tests the click point against rendered misspelled-word spans. */
  function findMisspellingAt(
    textarea: HTMLTextAreaElement,
    x: number,
    y: number,
  ): { word: string; start: number; end: number } | null {
    const overlay = textarea.parentElement?.querySelector('.text-box-overlay')
    if (!overlay) return null
    const spans = Array.from(overlay.querySelectorAll<HTMLElement>('.misspelled'))
    for (const span of spans) {
      const rect = span.getBoundingClientRect()
      if (x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom) {
        return {
          word: span.textContent ?? '',
          start: Number(span.dataset.start ?? '0'),
          end: Number(span.dataset.end ?? '0'),
        }
      }
    }
    return null
  }

  /** Opens the spell-check context menu for the misspelled word under the cursor. */
  async function openSpellMenu(
    textarea: HTMLTextAreaElement,
    shapeIndex: number,
    word: string,
    start: number,
    end: number,
    x: number,
    y: number,
  ): Promise<void> {
    let suggestions: string[] = []
    try {
      suggestions = await invoke<string[]>('spell_suggest', {
        word,
        max: SPELL_MAX_SUGGESTIONS,
      })
    } catch {
      suggestions = []
    }
    spellMenuTextarea = textarea
    spellMenuShapeIndex = shapeIndex
    spellMenu = { word, start, end, x, y, suggestions }
  }

  /** Right-click handler: shows the spell menu on a misspelled word, or offers
   *  a "Comment on selection" action when text is selected. */
  function handleContextMenu(event: MouseEvent, shapeIndex: number): void {
    if (readonly) return
    const textarea = event.currentTarget as HTMLTextAreaElement
    const hit = findMisspellingAt(textarea, event.clientX, event.clientY)
    if (hit) {
      event.preventDefault()
      void openSpellMenu(textarea, shapeIndex, hit.word, hit.start, hit.end, event.clientX, event.clientY)
      return
    }
    if (onCommentOnSelection) {
      const selStart = textarea.selectionStart ?? 0
      const selEnd = textarea.selectionEnd ?? 0
      if (selStart !== selEnd) {
        event.preventDefault()
        const shape = slide.shapes[shapeIndex]
        const shapeId =
          shape && shape.kind === 'text_box' ? (shape.value as TextBoxSnapshot).id ?? '' : ''
        const text = textarea.value
        commentMenu = {
          shapeId,
          shapeIndex,
          start: charOffsetToByte(text, Math.min(selStart, selEnd)),
          end: charOffsetToByte(text, Math.max(selStart, selEnd)),
          x: event.clientX,
          y: event.clientY,
        }
      }
    }
  }

  /** Fires the "Comment on selection" callback with the captured text range. */
  function applyCommentOnSelection(): void {
    const menu = commentMenu
    commentMenu = null
    if (!menu) return
    onCommentOnSelection?.({
      shapeId: menu.shapeId,
      shapeIndex: menu.shapeIndex,
      start: menu.start,
      end: menu.end,
      x: menu.x,
      y: menu.y,
    })
  }

  /** Closes the "comment on selection" context menu. */
  function closeCommentMenu(): void {
    commentMenu = null
  }

  /** Right-click handler for non-text shapes: offers "Add comment". */
  function handleShapeContextMenu(
    event: MouseEvent,
    shapeId: string | undefined,
    shapeIndex: number,
  ): void {
    if (readonly || !onShapeContextMenu || !shapeId) return
    event.preventDefault()
    onShapeContextMenu({ shapeId, shapeIndex, x: event.clientX, y: event.clientY })
  }

  /** Replaces the misspelled word with the chosen suggestion and re-checks. */
  function applySuggestion(replacement: string): void {
    const menu = spellMenu
    const textarea = spellMenuTextarea
    spellMenu = null
    spellMenuTextarea = null
    if (!menu || !textarea) return
    const text = textarea.value
    const next = text.slice(0, menu.start) + replacement + text.slice(menu.end)
    const paragraphs = currentParagraphs(spellMenuShapeIndex)
    if (!paragraphs || text.slice(menu.start, menu.end) !== menu.word) return
    const edited = replaceTextRange(paragraphs, { start: menu.start, end: menu.end, text: replacement })
    textarea.value = next
    const caret = menu.start + replacement.length
    textarea.focus()
    textarea.setSelectionRange(caret, caret)
    writeTextDraft(spellMenuShapeIndex, edited, undefined, true)
    updateTextSelection(textarea)
    void flushEdits().catch(() => {})
    scheduleSpellCheck(spellMenuShapeIndex, next)
  }

  /** Learns the misspelled word into the user dictionary and re-checks. */
  async function addToDictionary(): Promise<void> {
    const menu = spellMenu
    const textarea = spellMenuTextarea
    spellMenu = null
    spellMenuTextarea = null
    if (!menu || !textarea) return
    try {
      await invoke('spell_add_word', { word: menu.word })
    } catch {
      // Persistence failure should not crash the editor.
    }
    const text = textarea.value
    scheduleSpellCheck(spellMenuShapeIndex, text)
  }

  /** Closes the spell-check context menu. */
  function closeSpellMenu(): void {
    spellMenu = null
    spellMenuTextarea = null
  }

  // --- Canvas interaction (Wave 21): selection, drag-to-move, resize -------

  /** Inverse of `EMU_TO_PX`: converts CSS pixels back to EMU. */
  const PX_TO_EMU = 9525.0
  /** Pointer-drag movement threshold in CSS pixels (below this it is a click). */
  const DRAG_THRESHOLD_PX = 3
  /** Minimum shape side, in EMU, enforced while resizing. */
  const MIN_SIDE_EMU = 8 * PX_TO_EMU

  /** The eight resize-handle directions, clockwise from top-left. */
  type DragMode = 'move' | 'nw' | 'n' | 'ne' | 'e' | 'se' | 's' | 'sw' | 'w'
  const HANDLE_DIRECTIONS: DragMode[] = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w']

  /** Returns the bounding frame (EMU) for any shape kind, or undefined when the
   *  shape has no placeable frame. */
  function shapeFrameOf(shape: ShapeSnapshot): RectDto | undefined {
    switch (shape.kind) {
      case 'text_box':
        return (shape.value as TextBoxSnapshot).frame
      case 'image':
        return (shape.value as ImageShapeSnapshot).transform.frame
      case 'geometric':
        return (shape.value as GeometricShapeSnapshot).transform.frame
      case 'table':
        return (shape.value as TableShapeSnapshot).transform.frame
      case 'chart':
        return (shape.value as ChartShapeSnapshot).transform.frame
      case 'passthrough':
        return (shape.value as PassthroughSnapshot).frame
      default:
        return undefined
    }
  }

  /** Returns the rotation (degrees) for a shape kind (0 for text boxes). */
  function shapeRotationOf(shape: ShapeSnapshot): number {
    switch (shape.kind) {
      case 'image':
        return (shape.value as ImageShapeSnapshot).transform.rotation
      case 'geometric':
        return (shape.value as GeometricShapeSnapshot).transform.rotation
      case 'table':
        return (shape.value as TableShapeSnapshot).transform.rotation
      case 'chart':
        return (shape.value as ChartShapeSnapshot).transform.rotation
      default:
        return 0
    }
  }

  /** The frame to render for a shape: the live drag preview while it is being
   *  dragged/resized, otherwise its stored frame. */
  function liveFrame(shapeIndex: number, fallback: RectDto | undefined): RectDto | undefined {
    if (dragPreview && dragPreview.shapeIndex === shapeIndex) return dragPreview.frame
    return fallback
  }

  /** Whether a shape should show its move cursor and resize handles. */
  function isInteractiveShape(shapeIndex: number): boolean {
    return (
      !readonly &&
      shapeIndex === selectedShapeIndex &&
      shapeIndex !== editingShapeIndex &&
      shapeFrameOf(slide.shapes[shapeIndex]) !== undefined
    )
  }

  /** Active pointer-drag session (imperative, not reactive). */
  let dragStart: {
    pointerId: number
    slideId: string
    shapeIndex: number
    mode: DragMode
    startX: number
    startY: number
    startFrame: RectDto
    rotation: number
    moved: boolean
  } | null = null
  /** Live preview frame during a drag, driving optimistic re-rendering. */
  let dragPreview = $state<{ shapeIndex: number; frame: RectDto } | null>(null)
  let shapeCreateStart: { x: number; y: number } | null = null

  /** Frame of the currently selected, non-edited shape, used to position the
   *  resize-handle overlay (follows the live drag preview). Null when no shape
   *  is selected, is being edited, or has no placeable frame. */
  const selectionFrame = $derived.by<RectDto | null>(() => {
    if (readonly || selectedShapeIndex === null || selectedShapeIndex === editingShapeIndex) {
      return null
    }
    const shape = slide.shapes[selectedShapeIndex]
    if (!shape) return null
    return liveFrame(selectedShapeIndex, shapeFrameOf(shape)) ?? shapeFrameOf(shape) ?? null
  })

  /** Rotation of the selected shape's rendered surface. The overlay uses it so
   *  handles stay on rotated images, tables, charts, and geometric shapes. */
  const selectionRotation = $derived.by<number>(() => {
    if (selectionFrame === null || selectedShapeIndex === null) return 0
    const shape = slide.shapes[selectedShapeIndex]
    return shape ? shapeRotationOf(shape) : 0
  })

  /** Rotated line geometry can be selected and moved, but not resized until
   *  resize deltas are transformed into the line's local axis space. */
  const selectionSupportsResize = $derived.by<boolean>(() => {
    if (selectionFrame === null || selectedShapeIndex === null) return false
    const shape = slide.shapes[selectedShapeIndex]
    if (!shape) return false
    return supportsDirectResize(
      shape.kind,
      shape.kind === 'geometric' ? (shape.value as GeometricShapeSnapshot).geometry : undefined,
    )
  })

  /** Computes a moved/resized frame for the given mode and EMU deltas. */
  function applyDrag(mode: DragMode, start: RectDto, dxEmu: number, dyEmu: number): RectDto {
    if (mode === 'move') {
      return { x: start.x + dxEmu, y: start.y + dyEmu, width: start.width, height: start.height }
    }
    let x = start.x
    let y = start.y
    let width = start.width
    let height = start.height
    if (mode.includes('e')) width = Math.max(MIN_SIDE_EMU, start.width + dxEmu)
    if (mode.includes('s')) height = Math.max(MIN_SIDE_EMU, start.height + dyEmu)
    if (mode.includes('w')) {
      width = Math.max(MIN_SIDE_EMU, start.width - dxEmu)
      x = start.x + (start.width - width)
    }
    if (mode.includes('n')) {
      height = Math.max(MIN_SIDE_EMU, start.height - dyEmu)
      y = start.y + (start.height - height)
    }
    return { x, y, width, height }
  }

  /** Begins a drag (move or resize) session for a shape. */
  function beginDrag(event: PointerEvent, shapeIndex: number, mode: DragMode): void {
    if (event.button !== 0) return
    const shape = slide.shapes[shapeIndex]
    const frame = shapeFrameOf(shape)
    if (!frame) return
    // Resize handles sit above the body; stop the event so the body's move
    // pointer-down handler does not also run.
    if (mode !== 'move') event.stopPropagation()
    cancelDrag()
    dragStart = {
      pointerId: event.pointerId,
      slideId: slide.id,
      shapeIndex,
      mode,
      startX: event.clientX,
      startY: event.clientY,
      startFrame: { ...frame },
      rotation: shapeRotationOf(shape),
      moved: false,
    }
    window.addEventListener('blur', cancelDrag)
    window.addEventListener('pointercancel', cancelDrag)
    window.addEventListener('pointermove', onDragMove)
    window.addEventListener('pointerup', onDragUp)
  }

  /** Updates the live preview frame as the pointer moves. */
  function onDragMove(event: PointerEvent): void {
    if (!dragStart || event.pointerId !== dragStart.pointerId) return
    if ((event.buttons & 1) === 0 || dragStart.slideId !== slide.id) return cancelDrag()
    const dx = event.clientX - dragStart.startX
    const dy = event.clientY - dragStart.startY
    if (!dragStart.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return
    dragStart.moved = true
    const frame = applyDrag(
      dragStart.mode,
      dragStart.startFrame,
      (dx * PX_TO_EMU) / slideSurface.surfaceScale,
      (dy * PX_TO_EMU) / slideSurface.surfaceScale,
    )
    dragPreview = { shapeIndex: dragStart.shapeIndex, frame }
  }

  function cancelDrag(): void {
    window.removeEventListener('blur', cancelDrag)
    window.removeEventListener('pointercancel', cancelDrag)
    window.removeEventListener('pointermove', onDragMove)
    window.removeEventListener('pointerup', onDragUp)
    dragStart = null
    dragPreview = null
  }

  $effect(() => {
    void slide.id
    return cancelDrag
  })

  /** The release point is authoritative. A native menu or window switch
   * can interrupt pointer events and leave a stale preview position. */
  function onDragUp(event: PointerEvent): void {
    const start = dragStart
    if (!start || start.pointerId !== event.pointerId) return
    cancelDrag()
    if (!start.moved || start.slideId !== slide.id || event.button !== 0) return
    const dx = event.clientX - start.startX
    const dy = event.clientY - start.startY
    if (Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return
    const frame = applyDrag(start.mode, start.startFrame,
      dx * PX_TO_EMU / slideSurface.surfaceScale, dy * PX_TO_EMU / slideSurface.surfaceScale)
    if (!canDropShape(frame, slideSize)) return
    onUpdateShapeTransform?.({
      shapeIndex: start.shapeIndex,
      transform: { frame, rotation: start.rotation },
    })
  }

  /** Pointer-down on a shape body: selects it and begins a move drag (unless
   *  the shape is currently being text-edited). */
  function onShapePointerDown(event: PointerEvent, shapeIndex: number): void {
    if (readonly) return
    onSelectShape?.({ shapeIndex })
    if (event.target instanceof HTMLElement && event.target.closest('textarea, input, select, [contenteditable="true"]')) return
    if (shapeIndex === editingShapeIndex) return
    beginDrag(event, shapeIndex, 'move')
  }

  /** Keep keyboard focus and the selected shape aligned without reacting to child editors. */
  function onShapeFocus(event: FocusEvent, shapeIndex: number): void {
    if (shouldSelectShapeOnFocus(event, readonly, shapeIndex, selectedShapeIndex)) {
      onSelectShape?.({ shapeIndex })
    }
  }

  /** Selects a shape from the keyboard; Enter starts text editing when relevant. */
  function onShapeKeydown(event: KeyboardEvent, shapeIndex: number, isTextBox = false): void {
    if (readonly) return
    const action = shapeKeyboardAction(event, isTextBox)
    if (!action) return
    event.preventDefault()
    if (action === 'exit') {
      onEditShape?.({ shapeIndex: null })
      return
    }
    onSelectShape?.({ shapeIndex })
    if (action === 'edit') onEditShape?.({ shapeIndex })
    else if (slide.shapes[shapeIndex]?.kind === 'chart' && (event.key === 'Enter' || event.key === ' ')) {
      onEditChart?.({ slideId: slide.id, shapeIndex })
    }
  }

  /** Assistive technology can activate a button without a pointer-down event. */
  function onShapeClick(event: MouseEvent, shapeIndex: number, isTextBox = false): void {
    if (readonly || event.detail !== 0 || event.target !== event.currentTarget) return
    onSelectShape?.({ shapeIndex })
    if (isTextBox) onEditShape?.({ shapeIndex })
    else if (slide.shapes[shapeIndex]?.kind === 'chart') onEditChart?.({ slideId: slide.id, shapeIndex })
  }

  /** Converts a pointer coordinate into clamped slide EMUs. */
  function pointerToSlideEmu(event: PointerEvent): { x: number; y: number } | null {
    if (!canvasEl) return null
    const bounds = canvasEl.getBoundingClientRect()
    if (!bounds.width || !bounds.height) return null
    const widthEmu = slideSize?.widthEmu ?? 12_192_000
    const heightEmu = slideSize?.heightEmu ?? 6_858_000
    return {
      x: Math.min(Math.max(((event.clientX - bounds.left) / bounds.width) * widthEmu, 0), widthEmu),
      y: Math.min(Math.max(((event.clientY - bounds.top) / bounds.height) * heightEmu, 0), heightEmu),
    }
  }

  /** Starts a geometric creation drag on an empty region of the slide. */
  function onCanvasPointerDown(event: PointerEvent): void {
    if (readonly || !creatingShapeKind || event.button !== 0 || event.target !== canvasEl) return
    const point = pointerToSlideEmu(event)
    if (!point) return
    event.preventDefault()
    shapeCreateStart = point
    window.addEventListener('pointerup', onShapeCreatePointerUp, { once: true })
  }

  /** Completes a geometric click or drag creation. */
  function onShapeCreatePointerUp(event: PointerEvent): void {
    const start = shapeCreateStart
    shapeCreateStart = null
    if (!start || !creatingShapeKind) return
    const end = pointerToSlideEmu(event)
    if (!end) return
    if (creatingShapeKind === 'line') {
      onPlaceShape?.(linePlacementFromPoints(start, end))
      return
    }
    const width = Math.abs(end.x - start.x)
    const height = Math.abs(end.y - start.y)
    if (width < MIN_SIDE_EMU || height < MIN_SIDE_EMU) {
      onPlaceShape?.(null)
      return
    }
    onPlaceShape?.({
      frame: {
        x: Math.min(start.x, end.x),
        y: Math.min(start.y, end.y),
        width,
        height,
      },
    })
  }

  /** Double-click on a text box: enters text-edit mode. */
  function onTextBoxDblClick(shapeIndex: number): void {
    if (readonly) return
    if (shapeIndex !== editingShapeIndex) onEditShape?.({ shapeIndex })
  }

  /** Click on the empty canvas background: clears selection, or places a
   *  text box if text-box creation mode is armed. */
  function onCanvasClick(event: MouseEvent): void {
    if (readonly) return
    if (event.target !== canvasEl) return
    if (creatingTextBox && onPlaceTextBox) {
      onPlaceTextBox(event)
      return
    }
    if (creatingShapeKind) return
    onSelectShape?.({ shapeIndex: null })
  }

  /** Escape while editing exits text-edit mode but keeps the shape selected. */
  async function onEditKeydown(event: KeyboardEvent): Promise<void> {
    if (event.key !== 'Escape' || event.isComposing) return
    event.preventDefault()
    const target = event.currentTarget as HTMLTextAreaElement
    if (cellAddress(target)) {
      target.blur()
      return
    }
    const wrapper = target.closest<HTMLElement>('.text-box-container')
    onEditShape?.({ shapeIndex: null })
    target.blur()
    await tick()
    if (wrapper?.isConnected && wrapper.getAttribute('role') === 'button') wrapper.focus()
  }

  /** Reference to the textarea of the text box currently being edited. */
  let editBoxTextarea = $state<HTMLTextAreaElement | null>(null)

  // Focus the edited text box's textarea as soon as it mounts.
  $effect(() => {
    if (editingShapeIndex !== null && editBoxTextarea) {
      const textarea = editBoxTextarea
      untrack(() => textarea.focus())
      const syncSelection = (): void => {
        if (document.activeElement === textarea && compositionEdit?.textarea !== textarea) updateTextSelection(textarea)
      }
      document.addEventListener('selectionchange', syncSelection)
      return () => document.removeEventListener('selectionchange', syncSelection)
    }
  })

  $effect(() => {
    const textarea = cellTextarea
    if (!textarea) return
    const syncSelection = (): void => {
      if (document.activeElement === textarea && compositionEdit?.textarea !== textarea) updateTextSelection(textarea)
    }
    document.addEventListener('selectionchange', syncSelection)
    return () => document.removeEventListener('selectionchange', syncSelection)
  })

  /** The textarea's value update can move its selection to the end. */
  export function captureCellHistorySelection(): (() => void) | undefined {
    const textarea = cellTextarea
    if (!textarea || textSelection?.textarea !== textarea) return undefined

    const { start, end } = textareaRange(textarea)
    const direction = textarea.selectionDirection
    return () => {
      if (cellTextarea !== textarea || !textarea.isConnected) return
      const { length } = textarea.value
      textarea.setSelectionRange(Math.min(start, length), Math.min(end, length), direction)
      updateTextSelection(textarea)
    }
  }

  export function clearCellFormattingTarget(): void {
    cellTextarea?.blur()
    if (textSelection?.textarea === cellTextarea) textSelection = null
    if (typingFormat?.textarea === cellTextarea) typingFormat = null
    cellTextarea = null
  }

  // An undo, redo or another edit can replace the textarea value. Refresh only
  // when it still owns focus so a stale range cannot target different text.
  $effect(() => {
    void draftRevision
    void slide.shapes
    const textarea = document.activeElement === cellTextarea ? cellTextarea : editBoxTextarea
    if (textarea && document.activeElement === textarea && compositionEdit?.textarea !== textarea) {
      untrack(() => updateTextSelection(textarea))
    }
  })

  export function resetTextTypingFormat(): void {
    typingFormat = null
  }

  /** Names a chart using the information available to its audience. */
  function chartAccessibleLabel(chart: ChartShapeSnapshot, readonly: boolean): string {
    const subject = chart.title?.trim() || chart.data.value.series
      .map((series) => series.name.trim())
      .filter(Boolean)
      .join(', ')
    const label = `${chart.chartType[0].toUpperCase()}${chart.chartType.slice(1)} chart${subject ? `: ${subject}` : ''}`
    return readonly ? label : `${label}. Activate to edit chart data`
  }

  /** Builds a stable cache key for a chart shape. */
  function chartKey(shapeIndex: number, chart: ChartShapeSnapshot): string {
    return `${slide.id}:${shapeIndex}:${chart.chartType}:${chart.title ?? ''}:${JSON.stringify(chart.data)}`
  }

  /**
   * Renders the slide SVG and extracts the nested <svg> for the chart at the
   * given shape index. The chart is identified by counting chart shapes before
   * `shapeIndex` in the slide.
   */
  async function chartSvg(shapeIndex: number, chart: ChartShapeSnapshot): Promise<string> {
    const key = chartKey(shapeIndex, chart)
    const cached = chartSvgCache.get(key)
    if (cached !== undefined) return cached

    const svg = await invoke<string>('render_slide_svg', {
      slideId: slide.id,
      codeActiveStep,
    })
    const parsed = new DOMParser().parseFromString(svg, 'image/svg+xml')
    const svgs = Array.from(parsed.querySelectorAll('svg'))
    // The first <svg> is the slide root; nested <svg> elements are charts.
    const chartIndex = slide.shapes
      .slice(0, shapeIndex)
      .filter((s) => s.kind === 'chart').length
    const nested = svgs[chartIndex + 1]
    if (!nested) {
      throw new Error('chart SVG not found in rendered slide')
    }
    const clone = nested.cloneNode(true) as SVGSVGElement
    clone.removeAttribute('x')
    clone.removeAttribute('y')
    clone.setAttribute('width', '100%')
    clone.setAttribute('height', '100%')
    const serializer = new XMLSerializer()
    const result = serializer.serializeToString(clone)
    chartSvgCache.set(key, result)
    return result
  }
</script>

{#snippet formattedRun(run: RunDto, paragraph: ParagraphDto)}
  <span class={runClass(run)} style:font-size={runFontSize(run)} style:font-family={runFont(run, paragraph)} style:color={runColor(run)}>{run.text}</span>
{/snippet}

{#snippet formattedListMarker(marker: string, first: RunDto | undefined, paragraph: ParagraphDto)}
  <span class="list-marker" class:bold={first?.bold} class:italic={first?.italic}
    style:font-size={first && runFontSize(first)} style:font-family={first && runFont(first, paragraph)}
    style:color={first && runColor(first)}><span>{marker}&nbsp;</span></span>
{/snippet}

{#snippet formattedText(paragraphs: ParagraphDto[], fallbackAlign: string = 'left', tableCell = false)}
  {@const markers = paragraphListMarkers(paragraphs)}
  {#each paragraphs as paragraph, pIndex}
    {@const first = paragraph.runs.find(run => run.text.length > 0)}
    {@const marker = markers[pIndex]}
    {@const customStops = tableCell ? paragraph.style.tabStops ?? [] : []}
    {@const tabbed = tableCell && paragraph.runs.some(({ text }) => text.includes('\t'))}
    <p
      class={`formatted-paragraph ${readonlyParagraphClass(paragraph.style, pIndex)}`}
      style:font-family={paragraphFont(paragraph)}
      style:margin-left={paragraphIndent(paragraph.style.indentLevel)}
      style:text-align={paragraph.style.alignment ?? fallbackAlign}
      style:padding-left={marker ? `${marker.length + 0.75}ch` : undefined}
      style:line-height={tableCell ? spacingCss(paragraph.style.lineSpacing, true) : undefined}
      style:min-height={tableCell && paragraph.style.lineSpacing ? '1lh' : undefined}
      style:padding-block-start={tableCell ? spacingCss(paragraph.style.spaceBefore) : undefined}
      style:padding-block-end={tableCell ? spacingCss(paragraph.style.spaceAfter) : undefined}
      style:tab-size={tableCell && paragraph.style.defaultTabSize && paragraph.style.defaultTabSize > 0 ? toPx(paragraph.style.defaultTabSize) : undefined}
    >
      {#if tabbed}
        {#each tabbedRunLines(paragraph.runs) as fields, lineIndex}
          {#if fields.length > 1}
            <span class="tab-line" use:layoutTabFields={{ stops: customStops, defaultTabSize: paragraph.style.defaultTabSize, fieldCount: fields.length }}>
              {#if marker && lineIndex === 0}{@render formattedListMarker(marker, first, paragraph)}{/if}{#each fields as field, index}
                {#if index > 0}<span class="tab-separator">{'\t'}</span>{/if}<span data-tab-field class="tab-field"><span class="tab-prefix">{#each field.beforeDecimal as run}{@render formattedRun(run, paragraph)}{/each}</span>{#each field.afterDecimal as run}{@render formattedRun(run, paragraph)}{/each}</span>
              {/each}
            </span>
          {:else}
            <span class="tab-plain-line">
              {#if marker && lineIndex === 0}{@render formattedListMarker(marker, first, paragraph)}{/if}{#each [...fields[0].beforeDecimal, ...fields[0].afterDecimal] as run}
                {@render formattedRun(run, paragraph)}
              {/each}
            </span>
          {/if}
        {/each}
      {:else}
        {#if marker}{@render formattedListMarker(marker, first, paragraph)}{/if}{#each paragraph.runs as run}
          {@render formattedRun(run, paragraph)}
        {/each}
      {/if}
    </p>
  {/each}
{/snippet}

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<div
  class="canvas-footprint"
  style:width={canvasFootprintWidthPx}
  style:height={canvasFootprintHeightPx}
>
  <div
    class="canvas"
    class:high-contrast={highContrast}
    bind:this={canvasEl}
    style:width={canvasWidthPx}
    style:height={canvasHeightPx}
    style:background-color={toRgba(effectiveBackground)}
    style:color={defaultTextColor}
    style:font-family={fontStack(bodyFont)}
    style:transform={`scale(${slideSurface.surfaceScale})`}
    role="application"
    aria-label="Slide canvas"
    onpointerdown={onCanvasPointerDown}
    onclick={onCanvasClick}
  >
  {#if !readonly && placeholderGuides && placeholderGuides.length > 0}
    {#each placeholderGuides as guide}
      <div
        class="placeholder-guide"
        style:left={toPx(guide.frame.x)}
        style:top={toPx(guide.frame.y)}
        style:width={toPx(guide.frame.width)}
        style:height={toPx(guide.frame.height)}
        aria-hidden="true"
      >
        <span class="placeholder-guide-label">{guide.name}</span>
      </div>
    {/each}
  {/if}
  {#each slide.shapes as shape, shapeIndex}
    {#if shape.kind === 'text_box'}
      {@const textBox = shape.value as TextBoxSnapshot}
      {@const paragraphs = textBoxParagraphs(shapeIndex, textBox.paragraphs)}
      {@const frame = liveFrame(shapeIndex, textBox.frame) ?? textBox.frame}
      {@const isEditing = !readonly && shapeIndex === editingShapeIndex}
      {@const interactive = isInteractiveShape(shapeIndex)}
      <!-- The wrapper is tabbable only in button mode; editing exposes the textarea. -->
      <!-- svelte-ignore a11y_no_static_element_interactions, a11y_no_noninteractive_tabindex -->
      <div
        class="text-box-container"
        class:build-shape={buildStateFor(shapeIndex) !== undefined}
        class:selected={shapeIndex === selectedShapeIndex}
        class:draggable={interactive}
        data-shape-id={textBox.id}
        style:left={toPx(frame.x)}
        style:top={toPx(frame.y)}
        style:width={toPx(frame.width)}
        style:height={toPx(frame.height)}
        style:opacity={buildStateFor(shapeIndex)?.opacity}
        style:visibility={buildStateFor(shapeIndex)?.visibility}
        style:transform={buildStateFor(shapeIndex)?.transform}
        style:transition={buildStateFor(shapeIndex)?.transition}
        onpointerdown={(event) => onShapePointerDown(event, shapeIndex)}
        onfocus={(event) => onShapeFocus(event, shapeIndex)}
        onkeydown={(event) => onShapeKeydown(event, shapeIndex, true)}
        onclick={(event) => onShapeClick(event, shapeIndex, true)}
        ondblclick={() => onTextBoxDblClick(shapeIndex)}
        oncontextmenu={(event) => handleShapeContextMenu(event, textBox.id, shapeIndex)}
        tabindex={readonly || isEditing ? -1 : 0}
        role={readonly ? undefined : isEditing ? 'group' : 'button'}
        aria-label={readonly ? undefined : `Text box: ${textFromParagraphs(paragraphs).trim().replace(/\s+/g, ' ').slice(0, 120) || 'Empty'}`}
      >
        {#if isEditing}
          {@const typography = editorTypography(paragraphs)}
          {#key `${slide.id}:${textBox.id ?? shapeIndex}`}
            <div class="text-box-editor">
              <div class="text-box-readonly text-box-edit-preview" aria-hidden="true">
                {@render formattedText(paragraphs)}
              </div>
              <div class="text-box-overlay" style={typography.style} style:--list-marker-color={defaultTextColor} aria-hidden="true">
                {#each textBoxOverlay(shapeIndex, paragraphs) as line}
                  <div class="text-box-overlay-line">
                    {#if line.marker}<span class="editor-list-marker"><span>{line.marker}</span></span>{/if}{@html line.html || '&nbsp;'}
                  </div>
                {/each}
              </div>
              <textarea
                class="text-box"
                style={typography.style}
                style:color={typography.color}
                bind:this={editBoxTextarea}
                data-slide-id={slide.id}
                data-shape-index={shapeIndex}
                value={textBoxValue(shapeIndex, paragraphs)}
                onbeforeinput={(event) => handleBeforeInput(event, shapeIndex)}
                oninput={(event) => handleInput(event, shapeIndex)}
                oncompositionstart={(event) => startComposition(event, shapeIndex)}
                oncompositionend={(event) => finishComposition(event.currentTarget, shapeIndex)}
                onfocus={(event) => updateTextSelection(event.currentTarget)}
                onselect={(event) => updateTextSelection(event.currentTarget, compositionEdit?.textarea === event.currentTarget)}
                onkeyup={(event) => updateTextSelection(event.currentTarget, compositionEdit?.textarea === event.currentTarget)}
                onpointerup={(event) => updateTextSelection(event.currentTarget, compositionEdit?.textarea === event.currentTarget)}
                onscroll={syncScroll}
                onkeydown={onEditKeydown}
                oncontextmenu={(event) => handleContextMenu(event, shapeIndex)}
                onblur={(event) => handleBlur(event, shapeIndex)}
                aria-label="Editable text box"
              ></textarea>
            </div>
          {/key}
        {:else}
          <div class="text-box-readonly">
            {@render formattedText(paragraphs)}
          </div>
        {/if}
      </div>
    {:else if shape.kind === 'passthrough'}
      {@const obj = shape.value as PassthroughSnapshot}
      {@const passthroughIndex = slide.shapes.filter((s, i) => s.kind === 'passthrough' && i < shapeIndex).length}
      {@const interactive = isInteractiveShape(shapeIndex)}
      <!-- svelte-ignore a11y_no_static_element_interactions, a11y_no_noninteractive_tabindex -->
      <div
        class="passthrough"
        class:build-shape={buildStateFor(shapeIndex) !== undefined}
        class:selected={shapeIndex === selectedShapeIndex}
        class:draggable={interactive}
        data-shape-id={obj.id}
        onpointerdown={(event) => onShapePointerDown(event, shapeIndex)}
        onfocus={(event) => onShapeFocus(event, shapeIndex)}
        onkeydown={(event) => onShapeKeydown(event, shapeIndex)}
        onclick={(event) => onShapeClick(event, shapeIndex)}
        oncontextmenu={(event) => handleShapeContextMenu(event, obj.id, shapeIndex)}
        tabindex={readonly ? -1 : 0}
        role={readonly ? 'img' : 'button'}
        aria-label={`Preserved object: ${obj.label}`}
        style:left={obj.frame ? toPx(liveFrame(shapeIndex, obj.frame)?.x ?? obj.frame.x) : undefined}
        style:top={obj.frame ? toPx(liveFrame(shapeIndex, obj.frame)?.y ?? obj.frame.y) : `${1 + passthroughIndex * 0.5}rem`}
        style:right={obj.frame ? undefined : '1rem'}
        style:width={obj.frame ? toPx(liveFrame(shapeIndex, obj.frame)?.width ?? obj.frame.width) : undefined}
        style:height={obj.frame ? toPx(liveFrame(shapeIndex, obj.frame)?.height ?? obj.frame.height) : undefined}
        style:opacity={buildStateFor(shapeIndex)?.opacity}
        style:visibility={buildStateFor(shapeIndex)?.visibility}
        style:transform={buildStateFor(shapeIndex)?.transform}
        style:transition={buildStateFor(shapeIndex)?.transition}
      >
        [preserved object: {obj.label}]
      </div>
    {:else if shape.kind === 'image'}
      {@const image = shape.value as ImageShapeSnapshot}
      {@const description = image.altText?.trim()}
      {@const entry = media?.[image.mediaRef]}
      {@const frame = liveFrame(shapeIndex, image.transform.frame) ?? image.transform.frame}
      {@const rotation = image.transform.rotation}
      {@const interactive = isInteractiveShape(shapeIndex)}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Only the editable button is in the tab order.) -->
      <div
        class="image-container"
        class:build-shape={buildStateFor(shapeIndex) !== undefined}
        class:selected={shapeIndex === selectedShapeIndex}
        class:draggable={interactive}
        data-shape-id={image.id}
        onpointerdown={(event) => onShapePointerDown(event, shapeIndex)}
        onfocus={(event) => onShapeFocus(event, shapeIndex)}
        onkeydown={(event) => onShapeKeydown(event, shapeIndex)}
        onclick={(event) => onShapeClick(event, shapeIndex)}
        oncontextmenu={(event) => handleShapeContextMenu(event, image.id, shapeIndex)}
        tabindex={readonly ? -1 : 0}
        role={readonly ? 'img' : 'button'}
        aria-label={description && !readonly ? `Image: ${description}` : description || 'Image'}
        style:left={toPx(frame.x)}
        style:top={toPx(frame.y)}
        style:width={toPx(frame.width)}
        style:height={toPx(frame.height)}
        style:transform={imageTransform(rotation, shapeIndex)}
        style:opacity={buildStateFor(shapeIndex)?.opacity}
        style:visibility={buildStateFor(shapeIndex)?.visibility}
        style:transition={buildStateFor(shapeIndex)?.transition}
      >
        {#if entry}
          <img
            class="image"
            style={imageInnerStyle(image.crop)}
            src={dataUri(entry)}
            alt=""
            draggable="false"
          />
        {:else}
          <div class="image-missing">Missing image: {image.mediaRef}</div>
        {/if}
      </div>
    {:else if shape.kind === 'geometric'}
      {@const geometric = shape.value as GeometricShapeSnapshot}
      {@const frame = liveFrame(shapeIndex, geometric.transform.frame) ?? geometric.transform.frame}
      {@const rotation = geometric.transform.rotation}
      {@const interactive = isInteractiveShape(shapeIndex)}
      <!-- svelte-ignore a11y_no_static_element_interactions, a11y_no_noninteractive_tabindex -->
      <div
        class="geometric-container"
        class:build-shape={buildStateFor(shapeIndex) !== undefined}
        class:selected={shapeIndex === selectedShapeIndex}
        class:draggable={interactive}
        data-shape-id={geometric.id}
        onpointerdown={(event) => onShapePointerDown(event, shapeIndex)}
        onfocus={(event) => onShapeFocus(event, shapeIndex)}
        onkeydown={(event) => onShapeKeydown(event, shapeIndex)}
        onclick={(event) => onShapeClick(event, shapeIndex)}
        oncontextmenu={(event) => handleShapeContextMenu(event, geometric.id, shapeIndex)}
        tabindex={readonly ? -1 : 0}
        role={readonly ? 'img' : 'button'}
        aria-label={`Shape: ${typeof geometric.geometry === 'string' ? geometric.geometry.replaceAll('_', ' ') : 'rounded rectangle'}`}
        style:left={toPx(frame.x)}
        style:top={toPx(frame.y)}
        style:width={toPx(frame.width)}
        style:height={toPx(frame.height)}
        style:opacity={buildStateFor(shapeIndex)?.opacity}
        style:visibility={buildStateFor(shapeIndex)?.visibility}
        style:transform={geometricContainerTransform(geometric.geometry, rotation, shapeIndex)}
        style:transition={buildStateFor(shapeIndex)?.transition}
      >
        {@html geometricSvg(geometric, geometric.geometry === 'line' ? 0 : rotation)}
      </div>
    {:else if shape.kind === 'table'}
      {@const table = shape.value as TableShapeSnapshot}
      {@const tframe = liveFrame(shapeIndex, table.transform.frame) ?? table.transform.frame}
      {@const trot = table.transform.rotation}
      {@const colX = columnOffsets(table.columnWidths)}
      {@const rowY = rowOffsets(table.rows)}
      {@const interactive = isInteractiveShape(shapeIndex)}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="table-container"
        class:build-shape={buildStateFor(shapeIndex) !== undefined}
        class:selected={shapeIndex === selectedShapeIndex}
        class:draggable={interactive}
        data-shape-id={table.id}
        onpointerdown={(event) => onShapePointerDown(event, shapeIndex)}
        onfocus={(event) => onShapeFocus(event, shapeIndex)}
        onkeydown={(event) => onShapeKeydown(event, shapeIndex)}
        onclick={(event) => onShapeClick(event, shapeIndex)}
        oncontextmenu={(event) => handleShapeContextMenu(event, table.id, shapeIndex)}
        tabindex="-1"
        role="group"
        aria-label="Table"
        style:left={toPx(tframe.x)}
        style:top={toPx(tframe.y)}
        style:width={toPx(tframe.width)}
        style:height={toPx(tframe.height)}
        style:transform={tableTransform(trot, shapeIndex)}
        style:opacity={buildStateFor(shapeIndex)?.opacity}
        style:visibility={buildStateFor(shapeIndex)?.visibility}
        style:transition={buildStateFor(shapeIndex)?.transition}
      >
        {#each table.rows as row, rowIndex}
          {@const isHeader = table.headerRow && rowIndex === 0}
          {#each row.cells as cell, colIndex}
            {@const cleft = colX[colIndex] ?? 0}
            {@const ctop = rowY[rowIndex] ?? 0}
            {@const cwidth = table.columnWidths[colIndex] ?? 0}
            {@const cheight = row.height}
            {@const paragraphs = cellParagraphs(shapeIndex, rowIndex, colIndex, cell, isHeader)}
            {@const textarea = cellTextarea?.dataset.slideId === slide.id &&
              cellTextarea.dataset.shapeIndex === String(shapeIndex) &&
              cellTextarea.dataset.row === String(rowIndex) && cellTextarea.dataset.col === String(colIndex)
              ? cellTextarea : null}
            <div
              class="table-cell"
              style:left={toPx(cleft)}
              style:top={toPx(ctop)}
              style:width={toPx(cwidth)}
              style:height={toPx(cheight)}
              style:background-color={cellBackground(cell, isHeader)}
              style={cellBorders(cell, table.defaultBorders)}
            >
              {#if !readonly}
                {@const typography = textarea ? editorTypography(paragraphs, cell.align) : undefined}
                <textarea
                  class="table-cell-input"
                  readonly={lockCellEditing}
                  data-slide-id={slide.id}
                  data-shape-index={shapeIndex}
                  data-row={rowIndex}
                  data-col={colIndex}
                  style={typography?.style}
                  style:color={typography?.color}
                  value={editingValue(textarea, paragraphs)}
                  onfocus={(event) => {
                    onSelectShape?.({ shapeIndex })
                    cellTextarea = event.currentTarget
                    updateTextSelection(event.currentTarget)
                    onCellFocus?.({ shapeIndex, row: rowIndex, col: colIndex })
                  }}
                  onbeforeinput={(event) => handleBeforeInput(event, shapeIndex)}
                  oninput={(event) => handleInput(event, shapeIndex)}
                  oncompositionstart={(event) => startComposition(event, shapeIndex)}
                  oncompositionend={(event) => finishComposition(event.currentTarget, shapeIndex)}
                  onselect={(event) => updateTextSelection(event.currentTarget, compositionEdit?.textarea === event.currentTarget)}
                  onkeyup={(event) => updateTextSelection(event.currentTarget, compositionEdit?.textarea === event.currentTarget)}
                  onpointerup={(event) => updateTextSelection(event.currentTarget, compositionEdit?.textarea === event.currentTarget)}
                  onkeydown={onEditKeydown}
                  onblur={(event) => handleBlur(event, shapeIndex)}
                  aria-label={`Cell row ${rowIndex + 1} column ${colIndex + 1}`}
                ></textarea>
              {/if}
              <div class="table-cell-text" aria-hidden={!readonly}>
                {@render formattedText(paragraphs, cell.align, true)}
              </div>
            </div>
          {/each}
        {/each}
      </div>
    {:else if shape.kind === 'chart'}
      {@const chart = shape.value as ChartShapeSnapshot}
      {@const frame = liveFrame(shapeIndex, chart.transform.frame) ?? chart.transform.frame}
      {@const rotation = chart.transform.rotation}
      {@const interactive = isInteractiveShape(shapeIndex)}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Only the editable button is in the tab order.) -->
      <div
        class="chart-container"
        class:chart-readonly={readonly}
        class:build-shape={buildStateFor(shapeIndex) !== undefined}
        class:selected={shapeIndex === selectedShapeIndex}
        class:draggable={interactive}
        data-shape-id={chart.id}
        onpointerdown={(event) => onShapePointerDown(event, shapeIndex)}
        onfocus={(event) => onShapeFocus(event, shapeIndex)}
        onkeydown={(event) => onShapeKeydown(event, shapeIndex)}
        onclick={(event) => onShapeClick(event, shapeIndex)}
        oncontextmenu={(event) => handleShapeContextMenu(event, chart.id, shapeIndex)}
        tabindex={readonly ? -1 : 0}
        style:left={toPx(frame.x)}
        style:top={toPx(frame.y)}
        style:width={toPx(frame.width)}
        style:height={toPx(frame.height)}
        style:opacity={buildStateFor(shapeIndex)?.opacity}
        style:visibility={buildStateFor(shapeIndex)?.visibility}
        style:transform={chartTransform(rotation, shapeIndex)}
        style:transition={buildStateFor(shapeIndex)?.transition}
        ondblclick={() => !readonly && onEditChart?.({ slideId: slide.id, shapeIndex })}
        role={readonly ? 'img' : 'button'}
        aria-label={chartAccessibleLabel(chart, readonly)}
      >
        {#await chartSvg(shapeIndex, chart)}
          <div class="chart-loading">Loading chart…</div>
        {:then svg}
          {@html svg}
        {:catch}
          <div class="chart-fallback">Chart</div>
        {/await}
      </div>
    {/if}
  {/each}

  {#if selectionFrame}
    <div
      class="selection-overlay"
      style:left={toPx(selectionFrame.x)}
      style:top={toPx(selectionFrame.y)}
      style:width={toPx(selectionFrame.width)}
      style:height={toPx(selectionFrame.height)}
      style:transform={selectionRotation ? `rotate(${selectionRotation}deg)` : undefined}
    >
      {#if selectionSupportsResize}
        {#each HANDLE_DIRECTIONS as dir}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div
            class="resize-handle"
            data-handle={dir}
            onpointerdown={(event) => beginDrag(event, selectedShapeIndex!, dir)}
          ></div>
        {/each}
      {/if}
    </div>
  {/if}
  </div>
</div>

{#if spellMenu}
  <button
    type="button"
    class="spell-menu-backdrop"
    aria-label="Close spell-check menu"
    onclick={closeSpellMenu}
  ></button>
  <div
    class="spell-menu"
    style:left={`${spellMenu.x}px`}
    style:top={`${spellMenu.y}px`}
    role="menu"
    aria-label="Spell-check suggestions"
  >
    {#each spellMenu.suggestions as suggestion}
      <button
        type="button"
        class="spell-menu-item"
        role="menuitem"
        onclick={() => applySuggestion(suggestion)}
      >
        {suggestion}
      </button>
    {:else}
      <div class="spell-menu-empty">No suggestions</div>
    {/each}
    <div class="spell-menu-divider"></div>
    <button
      type="button"
      class="spell-menu-item spell-menu-add"
      role="menuitem"
      onclick={addToDictionary}
    >
      Add &ldquo;{spellMenu.word}&rdquo; to dictionary
    </button>
  </div>
{/if}

{#if commentMenu}
  <button
    type="button"
    class="spell-menu-backdrop"
    aria-label="Close comment menu"
    onclick={closeCommentMenu}
  ></button>
  <div
    class="spell-menu"
    style:left={`${commentMenu.x}px`}
    style:top={`${commentMenu.y}px`}
    role="menu"
    aria-label="Comment on selection"
  >
    <button
      type="button"
      class="spell-menu-item"
      role="menuitem"
      onclick={applyCommentOnSelection}
    >
      Comment on selection
    </button>
  </div>
{/if}

<style>
  .canvas {
    position: absolute;
    top: 0;
    left: 0;
    box-shadow: 0 0 0 1px #ccc;
    overflow: hidden;
    transform-origin: top left;
    font-size: 24px;
  }
  .canvas-footprint {
    position: relative;
    flex-shrink: 0;
  }
  .canvas.high-contrast .text-box,
  .canvas.high-contrast .table-cell-input:focus,
  .canvas.high-contrast .table-cell-text {
    color: #ffffff;
  }
  .canvas.high-contrast .text-box-readonly {
    color: #ffffff;
  }
  .canvas.high-contrast .text-box:focus {
    outline: 2px solid #ffd700;
  }
  .canvas.high-contrast .table-cell-input:focus {
    outline: 1px solid #ffd700;
  }
  .text-box-container {
    position: absolute;
  }
  .selected {
    outline: 3px solid #0070c0;
    outline-offset: 2px;
    z-index: 5;
  }
  .draggable {
    cursor: move;
  }
  .resize-handle {
    position: absolute;
    width: 9px;
    height: 9px;
    background: #fff;
    border: 1px solid #0070c0;
    border-radius: 1px;
    box-sizing: border-box;
    z-index: 6;
    pointer-events: auto;
  }
  .selection-overlay {
    position: absolute;
    pointer-events: none;
    z-index: 6;
    transform-origin: center;
  }
  .resize-handle[data-handle='nw'] {
    left: -5px;
    top: -5px;
    cursor: nwse-resize;
  }
  .resize-handle[data-handle='n'] {
    left: calc(50% - 4.5px);
    top: -5px;
    cursor: ns-resize;
  }
  .resize-handle[data-handle='ne'] {
    right: -5px;
    top: -5px;
    cursor: nesw-resize;
  }
  .resize-handle[data-handle='e'] {
    right: -5px;
    top: calc(50% - 4.5px);
    cursor: ew-resize;
  }
  .resize-handle[data-handle='se'] {
    right: -5px;
    bottom: -5px;
    cursor: nwse-resize;
  }
  .resize-handle[data-handle='s'] {
    left: calc(50% - 4.5px);
    bottom: -5px;
    cursor: ns-resize;
  }
  .resize-handle[data-handle='sw'] {
    left: -5px;
    bottom: -5px;
    cursor: nesw-resize;
  }
  .resize-handle[data-handle='w'] {
    left: -5px;
    top: calc(50% - 4.5px);
    cursor: ew-resize;
  }
  .placeholder-guide {
    position: absolute;
    box-sizing: border-box;
    border: 1.5px dashed rgba(0, 112, 192, 0.55);
    background: rgba(0, 112, 192, 0.04);
    pointer-events: none;
    z-index: 0;
  }
  .placeholder-guide-label {
    position: absolute;
    top: 2px;
    left: 4px;
    font-size: 0.7rem;
    color: rgba(0, 112, 192, 0.85);
    text-transform: capitalize;
    font-family: system-ui, sans-serif;
  }
  .text-box-editor {
    position: relative;
    width: 100%;
    height: 100%;
  }
  .text-box-edit-preview {
    position: absolute;
    inset: 0;
    pointer-events: none;
  }
  .text-box-editor:focus-within .text-box-edit-preview,
  .text-box-editor:not(:focus-within) .text-box-overlay {
    visibility: hidden;
  }
  .text-box-editor:not(:focus-within) .text-box {
    opacity: 0;
  }
  .text-box-overlay {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    margin: 0;
    border: 1px solid transparent;
    padding: 0.25rem;
    font-family: inherit;
    font-size: inherit;
    box-sizing: border-box;
    line-height: 1.3;
    white-space: pre-wrap;
    overflow-wrap: break-word;
    color: transparent;
    overflow: hidden;
    pointer-events: none;
    z-index: 0;
  }
  .text-box-overlay :global(.misspelled) {
    text-decoration: underline wavy #d00;
    text-decoration-skip-ink: none;
  }
  .text-box-overlay-line {
    position: relative;
    min-height: 1.3em;
  }
  .editor-list-marker {
    position: relative;
  }
  .editor-list-marker span {
    position: absolute;
    right: 0.5ch;
    color: var(--list-marker-color);
    white-space: nowrap;
  }
  .text-box {
    position: relative;
    z-index: 1;
  }
  .text-box {
    width: 100%;
    height: 100%;
    border: 1px dashed #999;
    background: transparent;
    resize: none;
    font-family: inherit;
    font-size: inherit;
    color: inherit;
    box-sizing: border-box;
    line-height: 1.3;
    padding: 0.25rem;
  }
  .text-box:focus {
    outline: 2px solid #0070c0;
  }
  .text-box-readonly {
    width: 100%;
    height: 100%;
    padding: 0.25rem;
    box-sizing: border-box;
    overflow: hidden;
  }
  .formatted-paragraph {
    margin: 0 0 0.5rem;
    white-space: pre-wrap;
    overflow-wrap: break-word;
    min-height: 1em;
  }
  .list-marker {
    position: relative;
  }
  .list-marker span {
    position: absolute;
    right: 0;
    white-space: nowrap;
  }
  .bold {
    font-weight: bold;
  }
  .italic {
    font-style: italic;
  }
  .underline {
    text-decoration-line: underline;
  }
  .strikethrough {
    text-decoration-line: line-through;
  }
  .underline.strikethrough {
    text-decoration-line: underline line-through;
  }
  .superscript {
    vertical-align: super;
    font-size: 0.7em;
  }
  .subscript {
    vertical-align: sub;
    font-size: 0.7em;
  }
  .code {
    font-family: 'Courier New', monospace;
  }
  .formatted-paragraph.heading-1 {
    font-size: 2em;
    font-weight: bold;
  }
  .formatted-paragraph.heading-2 {
    font-size: 1.5em;
    font-weight: bold;
  }
  .formatted-paragraph.heading-3 {
    font-size: 1.25em;
    font-weight: bold;
  }
  .formatted-paragraph.heading-4 {
    font-size: 1.1em;
    font-weight: bold;
  }
  .formatted-paragraph.heading-5 {
    font-size: 1em;
    font-weight: bold;
  }
  .formatted-paragraph.heading-6 {
    font-size: 0.9em;
    font-weight: bold;
  }
  .formatted-paragraph.blockquote {
    font-style: italic;
    border-left: 3px solid #ccc;
    padding-left: 0.5rem;
    margin-left: 0;
  }
  .formatted-paragraph.code-block {
    font-family: 'Courier New', monospace;
    background: #f5f5f5;
    padding: 0.25rem;
  }
  .formatted-paragraph.code-step-active {
    background: #fff3cd;
  }
  .formatted-paragraph.code-step-dimmed {
    opacity: 0.4;
  }
  .passthrough {
    position: absolute;
    padding: 0.5rem;
    border: 2px dashed #c00;
    color: #c00;
    background: rgba(255, 255, 255, 0.9);
  }
  .image-container {
    position: absolute;
    overflow: hidden;
  }
  .image {
    display: block;
  }
  .image-missing {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: #ccc;
    color: #444;
    border: 1px solid #666;
    font-size: 0.8rem;
    text-align: center;
    padding: 0.25rem;
  }
  .geometric-container {
    position: absolute;
    transform-origin: center;
  }
  .geometric-container :global(svg) {
    width: 100%;
    height: 100%;
    display: block;
    overflow: visible;
  }
  .table-container {
    position: absolute;
    box-sizing: content-box;
  }
  .table-cell {
    position: absolute;
    box-sizing: border-box;
    overflow: hidden;
  }
  .table-cell-input {
    position: absolute;
    inset: 0;
    box-sizing: border-box;
    width: 100%;
    height: 100%;
    border: none;
    background: transparent;
    resize: none;
    padding: 0.1rem 4px;
    font-family: inherit;
    font-size: 11pt;
    line-height: 1.25;
    outline: none;
  }
  .table-cell-input:not(:focus) {
    -webkit-text-fill-color: transparent;
    text-decoration: none !important;
    scrollbar-width: none;
  }
  .table-cell-input:focus + .table-cell-text {
    visibility: hidden;
  }
  .table-cell-input:focus {
    outline: 1px solid #0070c0;
    outline-offset: -1px;
  }
  .table-cell-text {
    box-sizing: border-box;
    pointer-events: none;
    width: 100%;
    height: 100%;
    padding: 0.1rem 4px;
    font-size: 11pt;
    line-height: 1.25;
    white-space: pre-wrap;
    overflow: hidden;
  }
  .table-cell-text .formatted-paragraph {
    margin-bottom: 0;
    tab-size: 0.5in;
  }
  .table-cell-input {
    tab-size: 0.5in;
  }
  .tab-line {
    display: block;
    white-space: pre;
    min-height: 1lh;
  }
  .tab-plain-line {
    display: block;
    min-height: 1lh;
  }
  .tab-field,
  .tab-prefix {
    display: inline-block;
  }
  .tab-field:global([data-wrap]) {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .tab-field:global([data-wrap]) .tab-prefix {
    display: inline;
  }
  .tab-field:global([data-wrap="new-line"]) {
    display: block;
  }
  .tab-separator {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  .chart-container {
    position: absolute;
    background: #fff;
    cursor: pointer;
  }
  .chart-container:not(.chart-readonly):hover {
    outline: 1px dashed #0070c0;
  }
  .chart-container :global(svg) {
    width: 100%;
    height: 100%;
    display: block;
  }
  .chart-loading,
  .chart-fallback {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #666;
    font-size: 0.85rem;
  }
  .spell-menu-backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    background: transparent;
    border: none;
    padding: 0;
    cursor: default;
  }
  .spell-menu {
    position: fixed;
    z-index: 51;
    min-width: 160px;
    max-width: 280px;
    padding: 0.2rem 0;
    background: #fff;
    border: 1px solid #ccc;
    border-radius: 4px;
    box-shadow: 0 4px 14px rgba(0, 0, 0, 0.2);
    display: flex;
    flex-direction: column;
  }
  .spell-menu-item {
    text-align: left;
    background: none;
    border: none;
    padding: 0.35rem 0.75rem;
    font-family: inherit;
    font-size: 0.85rem;
    cursor: pointer;
    color: #222;
  }
  .spell-menu-item:hover,
  .spell-menu-item:focus-visible {
    background: #e8f0fe;
  }
  .spell-menu-empty {
    padding: 0.35rem 0.75rem;
    font-size: 0.85rem;
    color: #888;
  }
  .spell-menu-divider {
    height: 1px;
    margin: 0.2rem 0;
    background: #e5e5e5;
  }
  .spell-menu-add {
    color: #444;
  }
</style>
