<script lang="ts">
	// "About this camera": the admin's text and photos, in a pop-up.
	// Esc, a click outside, or Close dismisses it.
	import { getAbout, type About } from '#lib/api.js';
	import AboutContent from './AboutContent.svelte';
	import CameraConditions from './CameraConditions.svelte';

	let { cameraId = $bindable<number | null>(null) }: { cameraId?: number | null } = $props();

	let dialog = $state<HTMLDialogElement>();
	let about = $state<About | null>(null);
	let failed = $state(false);

	$effect(() => {
		if (!dialog) return;
		if (cameraId !== null) {
			about = null;
			failed = false;
			const id = cameraId;
			getAbout(id)
				.then((a) => {
					if (cameraId === id) about = a;
				})
				.catch(() => (failed = true));
			if (!dialog.open) dialog.showModal();
		} else if (dialog.open) {
			dialog.close();
		}
	});
</script>

<dialog
	bind:this={dialog}
	class="bg-background text-foreground m-auto w-[min(42rem,calc(100vw-2rem))] max-w-none rounded-xl border p-0 shadow-xl backdrop:bg-black/60"
	aria-labelledby="about-title"
	data-testid="about-dialog"
	onclose={() => (cameraId = null)}
	onclick={(e) => {
		if (e.target === dialog) dialog?.close();
	}}
>
	<div class="flex max-h-[85svh] flex-col">
		<header class="flex items-center justify-between gap-2 border-b px-5 py-3">
			<h2 id="about-title" class="text-lg font-semibold">About {about?.name ?? 'this camera'}</h2>
			<button type="button" class="hover:bg-muted rounded-md px-2 py-1 text-sm" onclick={() => dialog?.close()}>
				Close
			</button>
		</header>
		<div class="flex flex-col gap-4 overflow-y-auto px-5 py-4">
			{#if cameraId !== null}
				<CameraConditions {cameraId} />
			{/if}
			{#if failed}
				<p class="text-destructive text-sm">Couldn’t load this. Please try again.</p>
			{:else if !about}
				<p class="text-muted-foreground text-sm">Loading…</p>
			{:else if !about.markdown.trim()}
				{#if !about.photos.length}<p class="text-muted-foreground text-sm">No description yet.</p>{/if}
			{:else}
				<AboutContent markdown={about.markdown} photos={about.photos} />
			{/if}
		</div>
	</div>
</dialog>
