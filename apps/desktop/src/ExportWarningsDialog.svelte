<script lang="ts">
  import { onMount } from 'svelte'

  let { title, warnings, onChoose }: {
    title: string
    warnings: string[]
    onChoose: (proceed: boolean) => void
  } = $props()
  let dialog: HTMLDialogElement
  let cancelButton: HTMLButtonElement

  onMount(() => {
    dialog.showModal()
    cancelButton.focus()
    return () => dialog.close()
  })
</script>

<dialog bind:this={dialog} aria-labelledby="export-changes-title"
  oncancel={(event) => { event.preventDefault(); onChoose(false) }}>
  <h2 id="export-changes-title">{title}</h2>
  <ul>
    {#each warnings as warning}
      <li>{warning}</li>
    {/each}
  </ul>
  <div class="actions">
    <button bind:this={cancelButton} type="button" onclick={() => onChoose(false)}>Cancel</button>
    <button class="primary" type="button" onclick={() => onChoose(true)}>Continue to Save…</button>
  </div>
</dialog>

<style>
  dialog {
    width: min(460px, calc(100vw - 3rem));
    padding: 1.5rem;
    border: 1px solid #d3dbea;
    border-radius: 14px;
    color: #243147;
    box-shadow: 0 24px 80px #172a4540;
  }
  dialog::backdrop { background: #14213d66; }
  h2 { font-size: 1.25rem; margin: 0 0 .75rem; }
  ul { max-height: 45vh; overflow-y: auto; padding-left: 1.25rem; font-size: .9rem; line-height: 1.6; }
  li + li { margin-top: .25rem; }
  .actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: .5rem; margin-top: 1.25rem; }
  button { background: #fff; border: 1px solid #cbd4e2; border-radius: 6px; padding: .65rem .85rem; color: #25344d; cursor: pointer; }
  button:hover { background: #f0f4fa; }
  button:focus-visible { outline: 3px solid #4b91e2; outline-offset: 3px; }
  .primary { background: #245eb3; border-color: #245eb3; color: white; }
  .primary:hover { background: #1c4a8e; }
</style>
