<script lang="ts">
	// Nest-box visits, newest first: when, how long, what was seen, plus the
	// arrival/departure clips and stills (straight from the bucket).
	import { listVisits, type Visit } from '#lib/api.js';
	import { ago } from '#lib/time.js';
	import { Button } from '#lib/components/ui/button/index.js';

	let visits = $state<Visit[]>([]);
	let nextBefore = $state<string | null>(null);
	let loading = $state(true);
	let failed = $state(false);

	async function load(before?: string) {
		loading = true;
		try {
			const page = await listVisits(before);
			visits = before ? [...visits, ...page.visits] : page.visits;
			nextBefore = page.next_before;
		} catch {
			failed = true;
		} finally {
			loading = false;
		}
	}

	$effect(() => {
		load();
	});

	const when = (iso: string) =>
		new Date(iso).toLocaleString([], { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

	function duration(v: Visit): string {
		if (!v.ended_at) return 'ongoing';
		const minutes = Math.round((new Date(v.ended_at).getTime() - new Date(v.started_at).getTime()) / 60000);
		return minutes < 1 ? 'under a minute' : minutes === 1 ? '1 minute' : `${minutes} minutes`;
	}

	const clipLabel = { arrival_clip: 'Arrival', departure_clip: 'Departure', still: 'Still' } as const;
</script>

<section class="flex flex-col gap-3" aria-label="Visits">
	<h2 class="text-lg font-semibold">Visits</h2>
	{#if failed}
		<p class="text-destructive text-sm">Couldn’t load visits. Please reload.</p>
	{:else if !loading && visits.length === 0}
		<p class="text-muted-foreground text-sm" data-testid="no-visits">
			No visits yet. When something moves in the box, it’ll show up here.
		</p>
	{/if}

	<ul class="flex flex-col gap-4">
		{#each visits as v (v.id)}
			{@const stills = v.media.filter((m) => m.kind === 'still')}
			{@const clips = v.media.filter((m) => m.kind !== 'still')}
			<li class="bg-card rounded-xl border p-4" data-testid="visit">
				<div class="flex flex-wrap items-baseline justify-between gap-2">
					<span class="font-medium">{when(v.started_at)}</span>
					<span class="text-muted-foreground text-sm">{ago(v.started_at)}</span>
				</div>
				<p class="text-muted-foreground text-sm">
					{v.camera} · {duration(v)}{v.label ? ` · ${v.label}` : ''}
				</p>

				{#if clips.length}
					<div class="mt-3 grid gap-3 sm:grid-cols-2">
						{#each clips as c (c.id)}
							<figure class="flex flex-col gap-1">
								<!-- preload="none": nothing downloads until you press play. -->
								<video
									class="aspect-video w-full rounded-lg bg-black"
									src={c.url}
									poster={stills[0]?.url}
									controls
									preload="none"
									playsinline
								>
									<track kind="captions" />
								</video>
								<figcaption class="text-muted-foreground text-xs">{clipLabel[c.kind]}</figcaption>
							</figure>
						{/each}
					</div>
				{/if}
				{#if stills.length}
					<div class="mt-3 flex gap-2 overflow-x-auto">
						{#each stills as s (s.id)}
							<img
								class="h-24 rounded-md"
								src={s.url}
								alt={`Nest box at ${new Date(s.captured_at).toLocaleTimeString()}`}
								loading="lazy"
							/>
						{/each}
					</div>
				{/if}
				{#if v.media.length === 0}
					<p class="text-muted-foreground mt-2 text-xs">No clips or stills yet.</p>
				{/if}
			</li>
		{/each}
	</ul>

	{#if nextBefore}
		<Button variant="outline" disabled={loading} onclick={() => load(nextBefore!)}>Show older visits</Button>
	{/if}
</section>
