<script lang="ts">
	// A full-size view of one visit's stills: Esc or a tap outside closes it;
	// ←/→ (or the buttons) step through the visit's stills.
	import type { VisitMedia } from '#lib/api.js';

	let { stills, index = $bindable<number | null>(null) }: { stills: VisitMedia[]; index?: number | null } =
		$props();

	let dialog = $state<HTMLDialogElement>();
	const current = $derived(index === null ? null : stills[index]);

	$effect(() => {
		if (!dialog) return;
		if (index !== null && !dialog.open) dialog.showModal();
		if (index === null && dialog.open) dialog.close();
	});

	function step(by: number) {
		if (index === null) return;
		index = (index + by + stills.length) % stills.length;
	}

	function onkeydown(e: KeyboardEvent) {
		if (e.key === 'ArrowRight') step(1);
		if (e.key === 'ArrowLeft') step(-1);
	}

	// A click on the dialog itself (not its contents) is a click on the backdrop.
	function onclick(e: MouseEvent) {
		if (e.target === dialog) dialog.close();
	}
</script>

<dialog
	bind:this={dialog}
	class="m-auto max-h-[95svh] max-w-[95vw] bg-transparent p-0 backdrop:bg-black/80"
	aria-label="Still"
	data-testid="still-viewer"
	onclose={() => (index = null)}
	{onkeydown}
	{onclick}
>
	{#if current}
		<figure class="flex flex-col items-center gap-2">
			<img
				class="max-h-[85svh] max-w-[95vw] rounded-lg object-contain"
				src={current.url}
				alt={`Nest box at ${new Date(current.captured_at).toLocaleTimeString()}`}
			/>
			<figcaption class="flex items-center gap-3 text-sm text-white">
				{#if stills.length > 1}
					<button type="button" class="rounded bg-white/15 px-3 py-1 hover:bg-white/25" onclick={() => step(-1)}
						>← Previous</button
					>
				{/if}
				<span data-testid="still-viewer-caption">
					{new Date(current.captured_at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}
					{#if stills.length > 1}· {index! + 1} of {stills.length}{/if}
				</span>
				{#if stills.length > 1}
					<button type="button" class="rounded bg-white/15 px-3 py-1 hover:bg-white/25" onclick={() => step(1)}
						>Next →</button
					>
				{/if}
				<button type="button" class="rounded bg-white/15 px-3 py-1 hover:bg-white/25" onclick={() => dialog?.close()}
					>Close</button
				>
			</figcaption>
		</figure>
	{/if}
</dialog>
