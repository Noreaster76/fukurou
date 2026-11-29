<script lang="ts">
	// Everyone's own alert settings: email and/or notifications on this
	// device, per camera; at most one alert a day per camera.
	import {
		getAlerts,
		sendTestPush,
		setAlerts,
		subscribeThisDevice,
		unsubscribeThisDevice,
		type AlertCamera,
		type AlertSettings
	} from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';

	let settings = $state<AlertSettings | null>(null);
	let note = $state<string | null>(null);
	let busy = $state(false);

	const pushSupported =
		typeof window !== 'undefined' && 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
	// iPhones/iPads allow web notifications only once the site is on the
	// Home Screen and opened from there.
	const iosNeedsHomeScreen =
		typeof window !== 'undefined' &&
		/iPhone|iPad/.test(navigator.userAgent) &&
		!window.matchMedia('(display-mode: standalone)').matches;

	async function load() {
		settings = await getAlerts();
	}
	$effect(() => {
		load();
	});

	async function change(camera: AlertCamera, email: boolean, push: boolean) {
		busy = true;
		note = null;
		try {
			if (push && !camera.push) await subscribeThisDevice(settings!.push_public_key);
			if (!push && camera.push) await unsubscribeThisDevice().catch(() => {});
			await setAlerts(camera.camera_id, email, push);
			await load();
			note = 'Saved.';
		} catch (e) {
			note = (e as Error).message;
		} finally {
			busy = false;
		}
	}

	async function test() {
		busy = true;
		try {
			await sendTestPush();
			note = 'Test notification sent to your devices.';
		} catch (e) {
			note = (e as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Alerts</Card.Title>
		<Card.Description>
			Hear about new visits by email, or as a notification from the fukurō web app on this phone or computer —
			at most one alert a day per camera.
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-4">
		{#if settings}
			{#each settings.cameras as camera (camera.camera_id)}
				<div class="flex flex-col gap-2" data-testid="alert-camera">
					<span class="font-medium">{camera.name}</span>
					<label class="flex items-center gap-2 text-sm">
						<input
							type="checkbox"
							checked={camera.email}
							disabled={busy}
							onchange={(e) => change(camera, e.currentTarget.checked, camera.push)}
						/>
						Email me
					</label>
					<label class="flex items-center gap-2 text-sm">
						<input
							type="checkbox"
							checked={camera.push}
							disabled={busy || !pushSupported || iosNeedsHomeScreen}
							onchange={(e) => change(camera, camera.email, e.currentTarget.checked)}
						/>
						Notifications on this device
					</label>
				</div>
			{/each}
			<p class="text-muted-foreground text-xs" data-testid="not-sms">
				“Notifications” are app notifications, like the ones other apps show — <strong>not text messages (SMS)</strong>.
				fukurō never needs your phone number.
			</p>
			{#if iosNeedsHomeScreen}
				<p class="text-muted-foreground text-sm">
					On iPhone and iPad: tap Share → <strong>Add to Home Screen</strong>, open fukurō from there, then turn
					notifications on.
				</p>
			{:else if !pushSupported}
				<p class="text-muted-foreground text-sm">This browser doesn’t support notifications.</p>
			{/if}
			{#if settings.push_subscriptions > 0}
				<Button variant="outline" size="sm" class="self-start" disabled={busy} onclick={test}>
					Send a test notification
				</Button>
			{/if}
		{:else}
			<p class="text-muted-foreground text-sm">Loading…</p>
		{/if}
		{#if note}
			<p class="text-sm" data-testid="alerts-note">{note}</p>
		{/if}
	</Card.Content>
</Card.Root>
