<script lang="ts">
	// Live view for one camera. Pressing "Watch live" asks the Pi to stream
	// (it starts within a few seconds); while the player is open we keep
	// saying so every 15 s. Closing it, or leaving the page, lets the stream
	// stop about 45 s later. Plays HLS: hls.js where the browser supports it,
	// natively on iPhone.
	import { onDestroy } from 'svelte';
	import { watchLive } from '#lib/api.js';
	import type Hls from 'hls.js';

	type Phase = 'idle' | 'starting' | 'live' | 'stuck';
	let { cameraId, phase = $bindable<Phase>('idle') }: { cameraId: number; phase?: Phase } = $props();
	let video = $state<HTMLVideoElement>();
	let hls: Hls | null = null;
	let keepAlive: ReturnType<typeof setInterval> | null = null;
	let startedAt = 0;

	export async function start() {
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

	export function stop() {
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

{#if phase !== 'idle'}
	<div class="flex flex-col gap-2" data-testid="live-view" data-phase={phase}>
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
				<span class="mr-1 inline-block size-2 rounded-full bg-red-500 align-middle"></span>Live, about 5–10 seconds
				behind. Sound is off — unmute in the player to listen.
			{/if}
		</p>
	</div>
{/if}
