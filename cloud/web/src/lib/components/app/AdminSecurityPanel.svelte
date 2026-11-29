<script lang="ts">
	// Admin-only: my passkeys, and whether admin actions are unlocked.
	import { deletePasskey, enrollPasskey, getPasskeys, verifyPasskey, type PasskeyStatus } from '#lib/api.js';
	import { passkeysSupported } from '#lib/webauthn.js';
	import { deviceName, possessive } from '#lib/device.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';

	let status = $state<PasskeyStatus | null>(null);
	let note = $state<string | null>(null);
	let busy = $state(false);
	// Who's signed in, for the default passkey name ("Gabe's Pixel 7").
	let { owner }: { owner: string } = $props();
	let newName = $state('');

	$effect(() => {
		deviceName().then((device) => {
			if (!newName) newName = possessive(owner, device);
		});
	});

	export async function refresh() {
		status = await getPasskeys();
	}

	$effect(() => {
		refresh();
	});

	const unlockedUntil = $derived(
		status?.step_up_until && status.step_up_until * 1000 > Date.now()
			? new Date(status.step_up_until * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
			: null
	);

	async function run(action: () => Promise<unknown>, success: string) {
		busy = true;
		note = null;
		try {
			await action();
			note = success;
		} catch (e) {
			// The browser throws NotAllowedError when the person cancels its
			// prompt, and InvalidStateError when this device already holds one of
			// our passkeys (we ask it to exclude those).
			if (e instanceof DOMException && e.name === 'NotAllowedError') note = 'Cancelled.';
			else if (e instanceof DOMException && e.name === 'InvalidStateError')
				note =
					'This device already has one of your fukurō passkeys — perhaps synced from another ' +
					'device by Google Password Manager or iCloud Keychain. No need to add another: use ' +
					'“Verify with passkey” here.';
			else note = (e as Error).message;
		} finally {
			await refresh();
			busy = false;
		}
	}

	// Adding a second passkey, or removing one, needs this session unlocked
	// first. Do that check automatically; if this device has no passkey to
	// check with, say how to add it instead.
	const NO_PASSKEY_HERE =
		'This device has no passkey for fukurō yet. To add one, click Add on a device that ' +
		'already has a passkey, and choose “Use a phone or tablet” to create it on this one.';

	async function unlockIfNeeded() {
		if (!status || status.passkeys.length === 0 || unlockedUntil) return;
		try {
			await verifyPasskey();
		} catch (e) {
			if (e instanceof DOMException && e.name === 'NotAllowedError') throw new Error(NO_PASSKEY_HERE);
			throw e;
		}
	}

	const add = () =>
		run(async () => {
			await unlockIfNeeded();
			await enrollPasskey(newName);
		}, 'Passkey added.');
	const verify = () => run(verifyPasskey, 'Verified.');
	const remove = (id: number) =>
		run(async () => {
			await unlockIfNeeded();
			const error = await deletePasskey(id);
			if (error) throw new Error(error);
		}, 'Passkey removed.');
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Admin security</Card.Title>
		<Card.Description data-testid="step-up-status">
			{#if !status}
				Checking…
			{:else if status.passkeys.length === 0}
				Admin actions need a passkey. Add one to continue.
			{:else if unlockedUntil}
				Admin actions unlocked until {unlockedUntil}.
			{:else}
				Admin actions are locked. Verify with a passkey to unlock them for 12 hours.
			{/if}
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-3">
		{#if !passkeysSupported}
			<p class="text-destructive text-sm">This browser doesn’t support passkeys.</p>
		{/if}
		{#if status && status.passkeys.length > 0}
			<ul class="flex flex-col gap-1 text-sm" data-testid="passkey-list">
				{#each status.passkeys as p (p.id)}
					<li class="flex items-center justify-between gap-2">
						<span>
							🔑 {p.name}
							<span class="text-muted-foreground">
								· added {new Date(p.created_at).toLocaleDateString()}{p.last_used_at
									? ` · last used ${new Date(p.last_used_at).toLocaleDateString()}`
									: ''}
							</span>
						</span>
						<Button size="sm" variant="ghost" disabled={busy} onclick={() => remove(p.id)}>Remove</Button>
					</li>
				{/each}
			</ul>
		{/if}
		{#if status && status.passkeys.length > 0 && !unlockedUntil}
			<Button disabled={busy || !passkeysSupported} onclick={verify}>Verify with passkey</Button>
		{/if}
		<form
			class="flex flex-col gap-2"
			onsubmit={(e) => {
				e.preventDefault();
				add();
			}}
		>
			<Label for="passkey-name">Add a passkey</Label>
			<div class="flex gap-2">
				<Input id="passkey-name" bind:value={newName} maxlength={60} />
				<Button type="submit" variant="secondary" disabled={busy || !passkeysSupported}>Add</Button>
			</div>
		</form>
		{#if note}
			<p class="text-sm" data-testid="security-note">{note}</p>
		{/if}
	</Card.Content>
</Card.Root>
