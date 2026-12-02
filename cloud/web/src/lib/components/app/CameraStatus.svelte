<script lang="ts">
	// One line per camera: is it working? So "no new visits" can't be
	// mistaken for "the owl is away" when really the camera is down.
	import { getCameras, type CameraHealth } from '#lib/api.js';
	import AboutCameraDialog from './AboutCameraDialog.svelte';
	import LiveView from './LiveView.svelte';

	// The camera whose "About" pop-up is open.
	let aboutCamera = $state<number | null>(null);

	let cameras = $state<CameraHealth[]>([]);
	let serverNow = $state(Date.now());

	async function refresh() {
		try {
			const r = await getCameras();
			cameras = r.cameras;
			serverNow = Date.parse(r.now);
		} catch {
			// Leave the last known status; the visit list reports load errors.
		}
	}
	$effect(() => {
		refresh();
		const every = setInterval(refresh, 60_000);
		return () => clearInterval(every);
	});

	const minutesAgo = (iso: string) => (serverNow - Date.parse(iso)) / 60_000;
	const ago = (iso: string) => {
		const m = Math.round(minutesAgo(iso));
		if (m < 1) return 'just now';
		if (m < 60) return `${m} min ago`;
		const h = Math.round(m / 60);
		if (h < 24) return `${h} hour${h === 1 ? '' : 's'} ago`;
		return new Date(iso).toLocaleString([], { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
	};

	type Status = { tone: 'ok' | 'warn' | 'down' | 'idle'; text: string };
	function status(c: CameraHealth): Status {
		if (!c.checked_in_at) return { tone: 'idle', text: 'not connected yet' };
		if (minutesAgo(c.checked_in_at) > 10)
			return { tone: 'down', text: `offline — last heard from ${ago(c.checked_in_at)}` };
		if (!c.streaming_at || minutesAgo(c.streaming_at) > 5)
			return {
				tone: 'warn',
				text: `no video from the camera${c.streaming_at ? ` since ${ago(c.streaming_at)}` : ''}`
			};
		return { tone: 'ok', text: `camera working (checked ${ago(c.checked_in_at)})` };
	}
	const dot = { ok: 'bg-green-500', warn: 'bg-amber-500', down: 'bg-red-500', idle: 'bg-muted-foreground/40' };
</script>

{#each cameras as c (c.name)}
	{@const s = status(c)}
	<p class="text-muted-foreground flex items-center gap-2 text-sm" data-testid="camera-status" data-tone={s.tone}>
		<span class={['inline-block size-2 shrink-0 rounded-full', dot[s.tone]]} aria-hidden="true"></span>
		<span><span class="text-foreground font-medium">{c.name}:</span> {s.text}</span>
		{#if c.has_about}
			<button type="button" class="ml-auto shrink-0 underline" onclick={() => (aboutCamera = c.id)}>
				About this camera
			</button>
		{/if}
	</p>
{/each}
<AboutCameraDialog bind:cameraId={aboutCamera} />
{#each cameras.filter((c) => c.checked_in_at) as c (c.id)}
	<LiveView cameraId={c.id} cameraName={c.name} />
{/each}
