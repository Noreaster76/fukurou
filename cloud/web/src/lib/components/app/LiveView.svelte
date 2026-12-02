<script lang="ts">
	// Live view for one camera. Pressing "Watch live" asks the Pi to stream
	// (it starts within a few seconds); while the player is open we keep
	// saying so every 15 s. Closing it, or leaving the page, lets the stream
	// stop about 45 s later. Plays HLS: hls.js where the browser supports it,
	// natively on iPhone.
	import { onDestroy } from 'svelte';
	import { watchLive } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import type Hls from 'hls.js';

	let { cameraId, cameraName }: { cameraId: number; cameraName: string } = $props();

	type Phase = 'idle' | 'starting' | 'live' | 'stuck';
	let phase = $state<Phase>('idle');
	let video = $state<HTMLVideoElement>();
	let hls: Hls | null = null;
	let keepAlive: ReturnType<typeof setInterval> | null = null;
	let startedAt = 0;

	async function start() {
		phase = 'starting';
		startedAt = Date.now();
		await ping();
		// Quick checks while starting; every 15 s once it's playing.
		keepAlive = setInterval(ping, 2_000);
	}

	async function ping() {
		try {
			const r = await watchLive(cameraId);
			if (r.status === 'live' && phase !== 'live') {
				phase = 'live';
				if (keepAlive) clearInterval(keepAlive);
				keepAlive = setInterval(ping, 15_000);
				await attach(r.playlist);
			} else if (r.status === 'starting' && phase === 'starting' && Date.now() - startedAt > 30_000) {
				phase = 'stuck';
			}
		} catch {
			// Network blip: the next ping retries.
		}
	}

	async function attach(url: string) {
		const el = video;
		if (!el) return;
		el.muted = true;
		const { default: HlsJs } = await import('hls.js');
		if (HlsJs.isSupported()) {
			// No worker: the site's security policy allows no blob: scripts.
			hls = new HlsJs({ enableWorker: false, liveSyncDurationCount: 2, manifestLoadingMaxRetry: 6 });
			hls.on(HlsJs.Events.ERROR, (_e, data) => {
				if (!data.fatal) return;
				if (data.type === HlsJs.ErrorTypes.MEDIA_ERROR) hls?.recoverMediaError();
				else hls?.startLoad();
			});
			hls.loadSource(url);
			hls.attachMedia(el);
		} else if (el.canPlayType('application/vnd.apple.mpegurl')) {
			el.src = url;
		}
		el.play().catch(() => {});
	}

	function stop() {
		if (keepAlive) clearInterval(keepAlive);
		keepAlive = null;
		hls?.destroy();
		hls = null;
		if (video) {
			video.removeAttribute('src');
			video.load();
		}
		phase = 'idle';
	}

	// Don't keep streaming to a hidden tab.
	function onvisibilitychange() {
		if (document.hidden && phase !== 'idle') stop();
	}

	onDestroy(stop);
</script>

<svelte:document {onvisibilitychange} />

<div class="bg-card flex flex-col gap-3 rounded-xl border p-4" data-testid="live-view" data-phase={phase}>
	<div class="flex items-center justify-between gap-2">
		<span class="font-medium">
			{#if phase === 'live'}<span class="mr-1 inline-block size-2 rounded-full bg-red-500 align-middle"></span>{/if}
			Live: {cameraName}
		</span>
		{#if phase === 'idle'}
			<Button size="sm" onclick={start}>▶ Watch live</Button>
		{:else}
			<Button size="sm" variant="outline" onclick={stop}>Stop</Button>
		{/if}
	</div>
	{#if phase !== 'idle'}
		<!-- svelte-ignore a11y_media_has_caption -->
		<video
			bind:this={video}
			class={['aspect-video w-full rounded-lg bg-black', phase !== 'live' && 'hidden']}
			controls
			autoplay
			muted
			playsinline
		></video>
		<p class="text-muted-foreground text-sm" data-testid="live-note">
			{#if phase === 'starting'}
				Connecting to the camera… (a few seconds)
			{:else if phase === 'stuck'}
				The camera isn’t sending video right now. Still trying…
			{:else}
				About 5–10 seconds behind real time. Sound is off — unmute in the player to listen.
			{/if}
		</p>
	{/if}
</div>
