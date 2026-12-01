<script lang="ts">
	// Admin: where the camera is, for its local time and weather. Viewers
	// see only the time and weather, never these coordinates.
	import { getLocation, setLocation, type CameraLocation } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import CameraConditions from './CameraConditions.svelte';

	let { cameraId }: { cameraId: number } = $props();

	let saved = $state<CameraLocation | null>(null);
	let lat = $state('');
	let lon = $state('');
	let busy = $state(false);
	let note = $state<{ text: string; error: boolean } | null>(null);
	// Bumped after saving, to reload the preview.
	let version = $state(0);

	$effect(() => {
		const id = cameraId;
		getLocation(id).then((l) => {
			if (cameraId !== id) return;
			saved = l;
			lat = l.latitude?.toString() ?? '';
			lon = l.longitude?.toString() ?? '';
		});
	});

	// Pasting "40.78858, -73.96610" (as map apps copy it) fills in both.
	function onpaste(event: ClipboardEvent) {
		const text = event.clipboardData?.getData('text') ?? '';
		const m = /^\s*(-?\d+(?:\.\d+)?)\s*[, ]\s*(-?\d+(?:\.\d+)?)\s*$/.exec(text);
		if (m) {
			event.preventDefault();
			lat = m[1];
			lon = m[2];
		}
	}

	function useThisDevice() {
		note = null;
		if (!('geolocation' in navigator)) {
			note = { text: 'This browser can’t share its location.', error: true };
			return;
		}
		busy = true;
		navigator.geolocation.getCurrentPosition(
			(p) => {
				lat = p.coords.latitude.toFixed(5);
				lon = p.coords.longitude.toFixed(5);
				note = { text: 'Filled in from this device. Check it, then Save.', error: false };
				busy = false;
			},
			(e) => {
				note = {
					text: e.code === e.PERMISSION_DENIED ? 'Location permission was denied.' : 'Couldn’t get this device’s location.',
					error: true
				};
				busy = false;
			},
			{ enableHighAccuracy: true, timeout: 15_000 }
		);
	}

	async function save(latitude: number | null, longitude: number | null, success: string) {
		busy = true;
		note = null;
		try {
			const result = await setLocation(cameraId, latitude, longitude);
			if (typeof result === 'string') {
				note = { text: result, error: true };
			} else {
				saved = result;
				lat = result.latitude?.toString() ?? '';
				lon = result.longitude?.toString() ?? '';
				note = { text: success, error: false };
				version++;
			}
		} catch (e) {
			const cancelled = e instanceof DOMException && e.name === 'NotAllowedError';
			note = { text: cancelled ? 'Cancelled — changes need a passkey check.' : (e as Error).message, error: true };
		} finally {
			busy = false;
		}
	}

	function submit(event: SubmitEvent) {
		event.preventDefault();
		const [a, b] = [Number(lat), Number(lon)];
		if (lat.trim() === '' || lon.trim() === '' || Number.isNaN(a) || Number.isNaN(b)) {
			note = { text: 'Enter both latitude and longitude as numbers, e.g. 40.78858 and -73.96610.', error: true };
			return;
		}
		save(a, b, 'Saved. Viewers now see the camera’s time and weather.');
	}

	const changed = $derived(
		saved !== null && (lat !== (saved.latitude?.toString() ?? '') || lon !== (saved.longitude?.toString() ?? ''))
	);
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Location</Card.Title>
		<Card.Description>
			For the camera’s local time and weather in “About this camera”. Viewers see the time and weather, never these
			coordinates. Weather comes from Open-Meteo, which is sent only a rounded location (about 1 km).
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-3">
		<form class="flex flex-col gap-3" onsubmit={submit}>
			<div class="grid grid-cols-2 gap-2">
				<div class="flex flex-col gap-1.5">
					<Label for="camera-lat">Latitude</Label>
					<Input id="camera-lat" inputmode="decimal" placeholder="40.78858" bind:value={lat} {onpaste} />
				</div>
				<div class="flex flex-col gap-1.5">
					<Label for="camera-lon">Longitude</Label>
					<Input id="camera-lon" inputmode="decimal" placeholder="-73.96610" bind:value={lon} {onpaste} />
				</div>
			</div>
			<p class="text-muted-foreground text-xs">
				Tip: in a map app, long-press the nest box’s spot and copy its coordinates; pasting “40.78858, -73.96610” fills
				in both boxes.
			</p>
			<div class="flex flex-wrap gap-2">
				<Button type="submit" disabled={busy || !changed}>Save location</Button>
				<Button type="button" variant="outline" disabled={busy} onclick={useThisDevice}>
					Use this device’s location
				</Button>
				{#if saved?.latitude !== null && saved?.latitude !== undefined}
					<Button
						type="button"
						variant="ghost"
						disabled={busy}
						onclick={() => save(null, null, 'Location removed. Viewers see the time but no weather.')}
					>
						Remove location
					</Button>
				{/if}
			</div>
		</form>
		{#if saved}
			<p class="text-muted-foreground text-sm" data-testid="camera-timezone">
				Time zone: <span class="text-foreground">{saved.timezone}</span>
				{saved.latitude !== null ? '(from the location)' : ''}
			</p>
		{/if}
		{#if note}
			<p class={['text-sm', note.error && 'text-destructive']} data-testid="location-note">{note.text}</p>
		{/if}
		<div class="border-t pt-3">
			<span class="text-sm font-medium">What viewers see</span>
			{#key version}
				<CameraConditions {cameraId} />
			{/key}
		</div>
	</Card.Content>
</Card.Root>
