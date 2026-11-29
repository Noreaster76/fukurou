<script lang="ts">
	// Admin-only: where the app's email comes from, and a test button.
	import {
		connectGmailUrl,
		disconnectGmail,
		ensureStepUp,
		getEmailStatus,
		sendTestEmail,
		type EmailStatus
	} from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';

	// Called after a passkey check, so the security panel can refresh.
	let { onSteppedUp }: { onSteppedUp?: () => void } = $props();

	let status = $state<EmailStatus | null>(null);
	let note = $state<string | null>(null);
	let busy = $state(false);

	$effect(() => {
		getEmailStatus().then((s) => (status = s));
	});

	// Disconnecting is a two-click action: the first click asks to confirm.
	let confirmingDisconnect = $state(false);

	async function disconnect() {
		if (!confirmingDisconnect) {
			confirmingDisconnect = true;
			return;
		}
		busy = true;
		try {
			await ensureStepUp();
			onSteppedUp?.();
		} catch {
			note = 'Disconnecting needs a passkey check.';
			confirmingDisconnect = false;
			busy = false;
			return;
		}
		const error = await disconnectGmail();
		confirmingDisconnect = false;
		note = error
			? `Disconnecting failed: ${error}`
			: 'Gmail disconnected. Sign-in codes, invitations and alerts can’t be emailed until you connect again.';
		status = await getEmailStatus();
		busy = false;
	}

	// Connecting Gmail is a trip to Google; unlock admin actions first.
	async function connect() {
		busy = true;
		try {
			await ensureStepUp();
			window.location.href = connectGmailUrl;
		} catch {
			note = 'Connecting Gmail needs a passkey check.';
			busy = false;
		}
	}

	async function test() {
		busy = true;
		const error = await sendTestEmail();
		note = error ? `Test email failed: ${error}` : 'Test email sent — check your inbox.';
		busy = false;
	}
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Email sending</Card.Title>
		<Card.Description data-testid="email-status">
			{#if !status}
				Checking…
			{:else if status.backend === 'log'}
				Development mode: emails are written to the server log, not sent.
			{:else if status.sender}
				Sending as {status.sender} (Gmail).
			{:else}
				Not connected. Sign-in codes, invitations and alerts can’t be emailed yet.
			{/if}
		</Card.Description>
	</Card.Header>
	<Card.Footer class="flex flex-wrap gap-2">
		{#if status?.backend === 'gmail'}
			<Button onclick={connect} disabled={busy} variant={status.sender ? 'outline' : 'default'}>
				{status.sender ? 'Reconnect Gmail' : 'Connect Gmail'}
			</Button>
		{/if}
		{#if status && (status.backend === 'log' || status.sender)}
			<Button variant="outline" onclick={test} disabled={busy}>Send test email</Button>
		{/if}
		{#if status?.backend === 'gmail' && status.sender}
			<Button variant={confirmingDisconnect ? 'destructive' : 'ghost'} onclick={disconnect} disabled={busy}>
				{confirmingDisconnect ? 'Really disconnect?' : 'Disconnect Gmail'}
			</Button>
		{/if}
	</Card.Footer>
	{#if note}
		<Card.Content><p class="text-sm" data-testid="email-note">{note}</p></Card.Content>
	{/if}
</Card.Root>
