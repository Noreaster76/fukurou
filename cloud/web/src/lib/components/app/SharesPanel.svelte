<script lang="ts">
	// Share links: my own (Profile), or everyone's (Admin → Sharing).
	import { listShares, revokeShare, type ShareLink } from '#lib/api.js';
	import { ago } from '#lib/time.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';

	let { all = false }: { all?: boolean } = $props();

	let links = $state<ShareLink[] | null>(null);
	let note = $state<{ text: string; error: boolean } | null>(null);
	let confirming = $state<number | null>(null);

	async function load() {
		links = await listShares(all);
	}
	$effect(() => {
		load();
	});

	async function turnOff(link: ShareLink) {
		if (confirming !== link.id) {
			confirming = link.id;
			return;
		}
		confirming = null;
		const error = await revokeShare(link.id);
		note = error ? { text: error, error: true } : { text: 'Link turned off.', error: false };
		await load();
	}

	const what = { arrival_clip: 'Arrival clip', departure_clip: 'Departure clip', still: 'Still' } as const;
	const date = (iso: string) =>
		new Date(iso).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
	function status(l: ShareLink): string {
		if (l.revoked_at) return `Turned off ${ago(l.revoked_at)}`;
		if (!l.active && new Date(l.expires_at) < new Date()) return `Expired ${ago(l.expires_at)}`;
		if (!l.active) return 'Not working (its creator no longer has access)';
		return `Works until ${date(l.expires_at)}`;
	}
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>{all ? 'Share links' : 'Your share links'}</Card.Title>
		<Card.Description>
			{all
				? 'Every link anyone has made in the past month. Turning one off stops it at once.'
				: 'Links you’ve made to clips and stills. Anyone with a link can open it until it expires or you turn it off.'}
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-3">
		{#if links === null}
			<p class="text-muted-foreground text-sm">Loading…</p>
		{:else if links.length === 0}
			<p class="text-muted-foreground text-sm" data-testid="no-shares">
				None yet. Use “🔗 Share” on any clip or still.
			</p>
		{:else}
			<ul class="flex flex-col divide-y">
				{#each links as l (l.id)}
					<li class="flex flex-wrap items-center justify-between gap-2 py-2" data-testid="share-row">
						<div class="flex flex-col">
							<span class="text-sm font-medium">{what[l.kind]} · {l.camera} · {date(l.captured_at)}</span>
							<span class="text-muted-foreground text-xs">
								{status(l)} · opened {l.views === 1 ? 'once' : `${l.views} times`}{all ? ` · by ${l.created_by}` : ''}
							</span>
						</div>
						{#if l.active}
							<Button size="sm" variant="outline" onclick={() => turnOff(l)}>
								{confirming === l.id ? 'Really turn off?' : 'Turn off'}
							</Button>
						{/if}
					</li>
				{/each}
			</ul>
		{/if}
		{#if note}<p class={['text-sm', note.error && 'text-destructive']} data-testid="shares-note">{note.text}</p>{/if}
	</Card.Content>
</Card.Root>
