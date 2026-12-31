import { invoke } from '@tauri-apps/api/core'

export const bundledFamilies = ['Inter', 'Source Serif 4', 'JetBrains Mono']

/** Fonts are already embedded in the renderer. Let WebKit synthesize emphasis
 * for preview and keep system fallbacks usable if a face cannot be loaded. */
export async function registerSlideFonts(): Promise<void> {
  for (const family of bundledFamilies) {
    try {
      const data = await invoke<ArrayBuffer>('bundled_font', { family })
      document.fonts.add(await new FontFace(family, data).load())
    } catch {
      console.warn('Using system font fallback for', family)
    }
  }
}
