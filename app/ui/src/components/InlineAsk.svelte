<script lang="ts">
  // A question answered in place, under the row that asked: a line of text (Return saves, Esc cancels), one of two
  // choices, or a confirmation with what it will do; a notice says what went wrong. No window pops up over the panel.
  import { onDestroy, onMount } from 'svelte';
  import { shown, t } from '../lib/i18n.svelte';
  import { answer, ask } from '../lib/ask.svelte';
  import { pageCurve } from '../lib/motion';
  import { composing, panel } from '../lib/ui.svelte';
  import type { Question } from '../lib/types';

  let { question, indent = 0, sheet = false }: { question: Question; indent?: number; sheet?: boolean } = $props();

  let field: HTMLInputElement | undefined = $state();
  let formBox: HTMLDivElement | undefined = $state();
  let buttons: HTMLDivElement | undefined = $state();
  // svelte-ignore state_referenced_locally
  let text = $state(question.value ?? '');
  // svelte-ignore state_referenced_locally
  let values = $state<Record<string, string>>(
    Object.fromEntries((question.fields ?? []).map((f) => [f.key, f.value ?? ''])),
  );
  const destructive = $derived(/删除|清除|移除|覆盖|关闭|停止|重置/.test(question.accept ?? ''));

  // Shown under a row, it tells the panel not to show its own sheet; the sheet itself must not count, or it would hide
  // itself the moment it appears.
  onMount(() => {
    if (!sheet) ask.placed++;
    // The focus comes into the question, its field or else its first button (取消, 好), so Esc cancels it rather than
    // going on to the panel's own Esc (back, or closing the panel). In WebKit, field.select() invokes revealSelection()
    // and scrolls the parent .viewport even when focus({ preventScroll: true }) was passed and overflow is hidden —
    // jumping the entire page up for 2 frames before the window grows to fit. Keep scrollTop locked during mount and
    // only scroll into view after the window finishes resizing if the panel hit maxHeight.
    const formInputs = formBox ? Array.from(formBox.querySelectorAll('input')) : [];
    const firstFormInput = formInputs.find((el) => !el.value) ?? formInputs[0] ?? null;
    const target = field ?? firstFormInput ?? buttons?.querySelector('button') ?? null;
    const scroller = target?.closest('.viewport') as HTMLElement | null;
    const savedTop = scroller?.scrollTop ?? 0;
    const restoreScroll = () => {
      if (scroller && scroller.scrollTop !== savedTop) scroller.scrollTop = savedTop;
    };
    if (field) {
      field.focus({ preventScroll: true });
      field.setSelectionRange(0, field.value.length);
    } else if (firstFormInput) {
      firstFormInput.focus({ preventScroll: true });
      if (firstFormInput.value) firstFormInput.setSelectionRange(0, firstFormInput.value.length);
    } else {
      buttons?.querySelector('button')?.focus({ preventScroll: true });
    }
    restoreScroll();
    const frame = requestAnimationFrame(restoreScroll);
    const settle = setTimeout(() => {
      if (!scroller || !target || !target.isConnected) return;
      if (scroller.scrollHeight <= scroller.clientHeight + 1) return;
      const box = (formBox ?? target).getBoundingClientRect();
      const view = scroller.getBoundingClientRect();
      if (box.bottom > view.bottom || box.top < view.top) {
        (formBox ?? target).scrollIntoView({ block: 'nearest', behavior: panel.reduceMotion ? 'instant' : 'smooth' });
      }
    }, panel.reduceMotion ? 20 : 340);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(settle);
    };
  });
  onDestroy(() => { if (!sheet) ask.placed--; });

  function submitForm() {
    answer({ ...values });
  }

  function keydown(event: KeyboardEvent) {
    // The panel's own Esc (back) and Return stay out of it while the question is open.
    event.stopPropagation();
    // Return and Esc that end the input method's composition are the input method's, not the question's.
    if (composing(event)) return;
    if (event.key === 'Escape') { event.preventDefault(); answer(null); }
    if (event.key === 'Enter' && question.kind === 'text') { event.preventDefault(); answer(text); }
    if (event.key === 'Enter' && question.kind === 'form') { event.preventDefault(); submitForm(); }
  }

  const grow = (_node: Element) => ({
    duration: panel.reduceMotion ? 0 : 140, easing: pageCurve,
    css: (t: number) => `opacity: ${t}`,
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Return and Esc answer from the field or either button) -->
<div class="ask" class:sheet class:notice={question.kind === 'notice'} style:margin-left="{indent}px" role="group"
  aria-label={shown(question.title)} onkeydown={keydown} in:grow>
  <!-- Under its row a field's title only repeats the row's name; what to type is the line that matters. -->
  {#if sheet || (question.kind !== 'text' && question.kind !== 'form')}<p class="title">{shown(question.title)}</p>{/if}
  {#if question.detail}<p class="detail" class:lead={!sheet && (question.kind === 'text' || question.kind === 'form')}>{shown(question.detail)}</p>{/if}
  {#if question.kind === 'text'}
    <input bind:this={field} class="field" type={question.hidden ? 'password' : 'text'} bind:value={text} autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false"
      aria-label={shown(question.title)} />
  {:else if question.kind === 'form' && question.fields?.length}
    <div class="form-fields" bind:this={formBox}>
      {#each question.fields as item (item.key)}
        <label class="field-group">
          <span class="field-label">{shown(item.label)}</span>
          <input class="field" type={item.hidden ? 'password' : 'text'} bind:value={values[item.key]}
            placeholder={item.placeholder ? shown(item.placeholder) : undefined}
            autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" />
        </label>
      {/each}
    </div>
  {/if}
  <div class="buttons" bind:this={buttons}>
    {#if question.kind === 'notice'}
      <button class="button pressable" onclick={() => answer(null)}>{t('好')}</button>
    {:else}
      <button class="button pressable" onclick={() => answer(question.kind === 'confirm' ? false : null)}>{t('取消')}</button>
      {#if question.kind === 'confirm'}
        <button class="button primary pressable" class:danger={destructive} onclick={() => answer(true)}>{question.accept ? shown(question.accept) : t('确定')}</button>
      {:else if question.kind === 'text'}
        <button class="button primary pressable" onclick={() => answer(text)}>{question.accept ? shown(question.accept) : t('保存')}</button>
      {:else if question.kind === 'form'}
        <button class="button primary pressable" onclick={submitForm}>{question.accept ? shown(question.accept) : t('保存')}</button>
      {:else if question.kind === 'choice'}
        {#each question.options ?? [] as [label, value] (value)}
          <button class="button primary pressable" onclick={() => answer(value)}>{shown(label)}</button>
        {/each}
      {/if}
    {/if}
  </div>
</div>

<style>
  .ask {
    margin: 2px 12px 8px;
    padding: 10px 12px;
    border-radius: 10px;
    background: color-mix(in srgb, var(--label) 5%, transparent);
    box-shadow: inset 0 0 0 0.5px var(--separator);
  }
  .ask.sheet {
    margin: 0;
    background: var(--solid);
    box-shadow: 0 0 0 0.5px var(--separator), 0 -6px 24px rgba(0, 0, 0, 0.16);
  }
  .ask.notice { background: color-mix(in srgb, var(--orange) 9%, transparent); }
  .ask.sheet.notice { background: color-mix(in srgb, var(--orange) 14%, var(--solid)); }
  .title { margin: 0; font-size: 12px; font-weight: 600; line-height: 1.35; }
  .detail { margin: 4px 0 0; font-size: 11px; line-height: 1.45; color: var(--secondary); white-space: pre-line; }
  .detail.lead { margin-top: 0; }
  .form-fields {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: 8px;
  }
  .field-group {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .field-label {
    font-size: 11px;
    font-weight: 500;
    color: var(--secondary);
  }
  .field {
    display: block;
    width: 100%;
    box-sizing: border-box;
    margin-top: 8px;
    height: 28px;
    padding: 0 8px;
    border-radius: 7px;
    border: 1px solid var(--separator);
    background: var(--solid);
    color: var(--label);
    font: inherit;
    font-size: 12px;
    outline: none;
  }
  .field-group .field { margin-top: 0; }
  .field::placeholder { color: color-mix(in srgb, var(--secondary) 62%, transparent); }
  .field:focus { border-color: var(--accent); box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 22%, transparent); }
  .buttons { display: flex; justify-content: flex-end; flex-wrap: wrap; gap: 6px; margin-top: 10px; }
  .button {
    --press-scale: 0.95;
    height: 26px;
    padding: 0 12px;
    border-radius: 7px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--label);
    background: color-mix(in srgb, var(--label) 8%, transparent);
  }
  .button:hover { background: color-mix(in srgb, var(--label) 12%, transparent); }
  .button.primary { color: var(--on-accent); background: var(--accent); }
  .button.primary:hover { background: color-mix(in srgb, var(--accent) 88%, black); }
  .button.danger { color: white; background: var(--red); }
  .button.danger:hover { background: color-mix(in srgb, var(--red) 88%, black); }
</style>
