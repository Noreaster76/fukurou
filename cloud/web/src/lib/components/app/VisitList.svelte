<script lang="ts">
	// Nest-box visits, newest first: when, how long, what was seen, plus the
	// arrival/departure clips and stills (straight from the bucket).
	import {
		deleteVisit,
		getCameras,
		listVisits,
		setPinned,
		type CameraHealth,
		type Visit,
		type VisitMedia
	} from '#lib/api.js';
	import { page } from '$app/state';
	import Trash2 from '@lucide/svelte/icons/trash-2';
	import { ago } from '#lib/time.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import StillViewer from './StillViewer.svelte';
	import CameraStatus from './CameraStatus.svelte';
	import LiveView from './LiveView.svelte';
	import ShareDialog from './ShareDialog.svelte';

	// The clip or still being shared (and its camera's name).
	let sharing = $state<VisitMedia | null>(null);
	let sharingCamera = $state('');

	// Live view: one button beside "Browse by date", the player below. (One
	// camera per site for now; the layout can change if that does.)
	let liveCamera = $state<CameraHealth | null>(null);
	let livePhase = $state<'idle' | 'starting' | 'live' | 'stuck'>('idle');
	let livePlayer = $state<{ start: () => Promise<void>; stop: () => void }>();
	$effect(() => {
		getCameras()
			.then((r) => (liveCamera = r.cameras.find((c) => c.checked_in_at) ?? null))
			.catch(() => {});
	});
	function toggleLive() {
		if (livePhase === 'idle') livePlayer?.start();
		else livePlayer?.stop();
	}
	import VisitCalendar, { type Range } from './VisitCalendar.svelte';

	// Browsing by date: the chosen day or hour (null: the latest visits).
	let range = $state<Range | null>(null);
	let browsing = $state(false);

	// Admins can delete a visit (e.g. a false alarm) — two clicks.
	const isAdmin = $derived(page.data.me?.role === 'admin');
	let confirmingDelete = $state<number | null>(null);
	let deleteNote = $state<{ visitId: number; text: string } | null>(null);
	async function removeVisit(v: Visit) {
		if (confirmingDelete !== v.id) {
			confirmingDelete = v.id;
			return;
		}
		confirmingDelete = null;
		try {
			const error = await deleteVisit(v.id);
			if (error) deleteNote = { visitId: v.id, text: error };
			else visits = visits.filter((x) => x.id !== v.id);
		} catch (e) {
			const cancelled = e instanceof DOMException && e.name === 'NotAllowedError';
			deleteNote = { visitId: v.id, text: cancelled ? 'Cancelled — deleting needs a passkey check.' : (e as Error).message };
		}
	}

	// Only visits where an animal was detected, unless asked for all (motion
	// alone is mostly light: the entrance hole, sunbeams, day/night switching).
	// Remembered on this device.
	const ALL_KEY = 'fukurou-show-motion-only';
	let showAll = $state(
		(() => {
			try {
				return localStorage.getItem(ALL_KEY) === '1';
			} catch {
				return false;
			}
		})()
	);
	function setShowAll(value: boolean) {
		showAll = value;
		try {
			if (value) localStorage.setItem(ALL_KEY, '1');
			else localStorage.removeItem(ALL_KEY);
		} catch {
			// Storage blocked: applies to this page only.
		}
	}
	let calendar = $state<{ clear: () => void }>();

	// The still open full size: which visit's stills, and which one.
	let viewing = $state<{ stills: VisitMedia[]; index: number | null }>({ stills: [], index: null });

	let visits = $state<Visit[]>([]);
	let nextBefore = $state<string | null>(null);
	let loading = $state(true);
	let failed = $state(false);

	async function load(before?: string) {
		loading = true;
		try {
			const page = await listVisits({ before: before ?? range?.before, after: range?.after, animalsOnly: !showAll });
			visits = before ? [...visits, ...page.visits] : page.visits;
			nextBefore = page.next_before;
			// Arriving from an alert link (…/#visit-42): scroll to that visit.
			if (!before && !range && location.hash.startsWith('#visit-')) {
				requestAnimationFrame(() => document.querySelector(location.hash)?.scrollIntoView());
			}
		} catch {
			failed = true;
		} finally {
			loading = false;
		}
	}

	// (Re)load from the top whenever the chosen day/hour, or the filter, changes.
	$effect(() => {
		void range;
		void showAll;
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

	// Pinned media are kept forever; everything else ages out under the
	// storage budget (oldest first).
	async function togglePin(m: VisitMedia) {
		const next = !m.pinned;
		m.pinned = next; // optimistic
		try {
			await setPinned(m.id, next);
		} catch {
			m.pinned = !next;
		}
	}
</script>

{#snippet pin(m: VisitMedia)}
	<button
		type="button"
		class={['rounded px-1.5 py-0.5 text-xs', m.pinned ? 'bg-primary text-primary-foreground' : 'hover:bg-muted']}
		aria-pressed={m.pinned}
		title={m.pinned ? 'Pinned: kept forever. Click to unpin.' : 'Pin to keep forever'}
		onclick={() => togglePin(m)}
	>
		📌 {m.pinned ? 'Pinned' : 'Pin'}
	</button>
{/snippet}

{#snippet share(m: VisitMedia, camera: string)}
	<button
		type="button"
		class="hover:bg-muted rounded px-1.5 py-0.5 text-xs"
		title="Make a link anyone can open"
		onclick={() => {
			sharingCamera = camera;
			sharing = m;
		}}
	>
		🔗 Share
	</button>
{/snippet}

<section class="flex flex-col gap-3" aria-label="Visits">
	<div class="flex items-center justify-between gap-2">
		<h2 class="text-lg font-semibold">Visits</h2>
		<div class="flex flex-wrap justify-end gap-2">
			{#if liveCamera}
				<Button variant={livePhase === 'idle' ? 'outline' : 'secondary'} size="sm" onclick={toggleLive}>
					{livePhase === 'idle' ? '▶ Watch live' : '■ Stop live'}
				</Button>
			{/if}
			<Button variant="outline" size="sm" aria-expanded={browsing} onclick={() => (browsing = !browsing)}>
				📅 {browsing ? 'Hide calendar' : 'Browse by date'}
			</Button>
		</div>
	</div>
	{#if liveCamera}
		<LiveView cameraId={liveCamera.id} bind:phase={livePhase} bind:this={livePlayer} />
	{/if}
	<CameraStatus />
	<!-- Hidden rather than removed, so it remembers the chosen day. -->
	<div class="bg-card rounded-xl border p-4" hidden={!browsing}>
		<VisitCalendar bind:this={calendar} bind:range animalsOnly={!showAll} />
	</div>
	<label class="text-muted-foreground flex items-center gap-2 text-sm">
		<input type="checkbox" checked={showAll} onchange={(e) => setShowAll(e.currentTarget.checked)} />
		Also show motion-only visits (usually light changes, not animals)
	</label>
	{#if range}
		<div class="flex items-center gap-2 text-sm" data-testid="visit-filter">
			<span>Showing <strong>{range.label}</strong></span>
			<button type="button" class="underline" onclick={() => (calendar ? calendar.clear() : (range = null))}>
				Show latest
			</button>
		</div>
	{/if}
	{#if failed}
		<p class="text-destructive text-sm">Couldn’t load visits. Please reload.</p>
	{:else if !loading && visits.length === 0}
		<p class="text-muted-foreground text-sm" data-testid="no-visits">
			{range
				? 'No visits then.'
				: showAll
					? 'No visits yet. When something moves in the box, it’ll show up here.'
					: 'No visits with an animal yet. They’ll show up here when one is spotted.'}
		</p>
	{/if}

	<ul class="flex flex-col gap-4">
		{#each visits as v (v.id)}
			{@const stills = v.media.filter((m) => m.kind === 'still')}
			{@const clips = v.media.filter((m) => m.kind !== 'still')}
			<li class="bg-card scroll-mt-4 rounded-xl border p-4" data-testid="visit" id={`visit-${v.id}`}>
				<div class="flex flex-wrap items-baseline justify-between gap-2">
					<span class="font-medium">{when(v.started_at)}</span>
					<span class="text-muted-foreground text-sm">{ago(v.started_at)}</span>
				</div>
				<div class="flex flex-wrap items-baseline justify-between gap-2">
					<p class="text-muted-foreground text-sm">
						<!-- Frigate's label is a guess from a general-purpose model, which
						     sees an owl from above as a "cat"; say only that it saw an animal. -->
						{v.camera} · {duration(v)} · {v.detected
							? 'animal detected'
							: v.night_motion
								? 'movement after dark'
								: 'motion only'}
					</p>
					{#if isAdmin}
						<button
							type="button"
							class={[
								'inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-xs font-medium',
								confirmingDelete === v.id
									? 'border-destructive bg-destructive text-white'
									: 'border-destructive/20 text-destructive/60 hover:border-destructive/50 hover:bg-destructive/10 hover:text-destructive'
							]}
							title="Delete this visit and its clips and stills (admins only)"
							onclick={() => removeVisit(v)}
						>
							<Trash2 class="size-3.5" aria-hidden="true" />
							{confirmingDelete === v.id ? 'Really delete this visit?' : 'Delete visit'}
						</button>
					{/if}
				</div>
				{#if deleteNote?.visitId === v.id}
					<p class="text-destructive text-sm" data-testid="delete-note">{deleteNote.text}</p>
				{/if}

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
								<figcaption class="text-muted-foreground flex items-center justify-between text-xs">
									{clipLabel[c.kind]}
									<span class="flex gap-1">{@render pin(c)}{@render share(c, v.camera)}</span>
								</figcaption>
							</figure>
						{/each}
					</div>
				{/if}
				{#if stills.length}
					<div class="mt-3 flex gap-2 overflow-x-auto">
						{#each stills as s, i (s.id)}
							<figure class="flex shrink-0 flex-col items-start gap-1">
								<button
									type="button"
									class="cursor-zoom-in rounded-md"
									title="View full size"
									aria-label={`View the ${new Date(s.captured_at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })} still full size`}
									onclick={() => (viewing = { stills, index: i })}
								>
									<img
										class="h-24 rounded-md"
										src={s.url}
										alt={`Nest box at ${new Date(s.captured_at).toLocaleTimeString()}`}
										loading="lazy"
									/>
								</button>
								<span class="flex gap-1">{@render pin(s)}{@render share(s, v.camera)}</span>
							</figure>
						{/each}
					</div>
				{/if}
				{#if v.media.length === 0}
					<p class="text-muted-foreground mt-2 text-xs">
						No clips or stills{v.ended_at ? ' (older ones are removed to save space unless pinned)' : ' yet'}.
					</p>
				{/if}
			</li>
		{/each}
	</ul>

	<StillViewer stills={viewing.stills} bind:index={viewing.index} />
	<ShareDialog bind:media={sharing} camera={sharingCamera} />

	{#if nextBefore}
		<Button variant="outline" disabled={loading} onclick={() => load(nextBefore!)}>Show older visits</Button>
	{/if}
</section>
