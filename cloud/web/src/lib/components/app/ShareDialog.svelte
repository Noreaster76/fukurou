<script lang="ts">
	// "Share" for one clip or still: pick how long the link lasts, create it,
	// then copy it or hand it to the phone's share sheet.
	import { createShare, type VisitMedia } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';

	let { media = $bindable<VisitMedia | null>(null), camera = '' }: { media?: VisitMedia | null; camera?: string } = $props();

	let dialog = $state<HTMLDialogElement>();
	let days = $state(7);
	let link = $state<{ url: string; expires_at: string } | null>(null);
	let note = $state<string | null>(null);
	let busy = $state(false);
	const canShare = typeof navigator !== 'undefined' && 'share' in navigator;
	const what = $derived(media?.kind === 'still' ? 'still' : 'clip');

	$effect(() => {
		if (!dialog) return;
		if (media && !dialog.open) {
			link = null;
			note = null;
			days = 7;
			dialog.showModal();
		} else if (!media && dialog.open) {
			dialog.close();
		}
	});

	async function create() {
		busy = true;
		note = null;
		const result = await createShare(media!.id, days);
		busy = false;
		if (typeof result === 'string') note = result;
		else link = result;
	}

	async function copy() {
		try {
			await navigator.clipboard.writeText(link!.url);
			note = 'Link copied.';
		} catch {
			note = 'Couldn’t copy — select the link and copy it.';
		}
	}

	async function shareSheet() {
		try {
			await navigator.share({ title: `A ${what} from ${camera}`, url: link!.url });
		} catch {
			// Cancelled.
		}
	}

	const until = (iso: string) =>
		new Date(iso).toLocaleString([], { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
</script>

<dialog
	bind:this={dialog}
	class="bg-background text-foreground m-auto w-[min(28rem,calc(100vw-2rem))] rounded-xl border p-0 shadow-xl backdrop:bg-black/60"
	aria-labelledby="share-title"
	data-testid="share-dialog"
	onclose={() => (media = null)}
	onclick={(e) => {
		if (e.target === dialog) dialog?.close();
	}}
>
	<div class="flex flex-col gap-4 p-5">
		<h2 id="share-title" class="text-lg font-semibold">Share this {what}</h2>
		{#if !link}
			<p class="text-muted-foreground text-sm">
				Anyone with the link can watch and download it — no sign-in needed — until it expires. You can turn it off at
				any time on your Profile page.
			</p>
			<fieldset class="flex flex-col gap-2">
				<legend class="mb-1 text-sm font-medium">Link works for</legend>
				{#each [[1, '1 day'], [7, '7 days'], [30, '30 days']] as [value, label] (value)}
					<label class="flex items-center gap-2 text-sm">
						<input type="radio" name="share-days" value={value} bind:group={days} />
						{label}
					</label>
				{/each}
			</fieldset>
			<div class="flex gap-2">
				<Button disabled={busy} onclick={create}>Create link</Button>
				<Button variant="ghost" onclick={() => dialog?.close()}>Cancel</Button>
			</div>
		{:else}
			<input
				class="bg-muted w-full rounded-md border px-3 py-2 font-mono text-sm"
				readonly
				value={link.url}
				aria-label="Share link"
				onfocus={(e) => e.currentTarget.select()}
			/>
			<p class="text-muted-foreground text-sm">Works until {until(link.expires_at)}.</p>
			<div class="flex flex-wrap gap-2">
				<Button onclick={copy}>Copy link</Button>
				{#if canShare}<Button variant="secondary" onclick={shareSheet}>Share…</Button>{/if}
				<Button variant="ghost" onclick={() => dialog?.close()}>Done</Button>
			</div>
		{/if}
		{#if note}<p class="text-sm" data-testid="share-note">{note}</p>{/if}
	</div>
</dialog>
