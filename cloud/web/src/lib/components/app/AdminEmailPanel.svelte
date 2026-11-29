<script lang="ts">
	// Admin-only: where the app's email comes from, and a test button.
	import { connectGmailUrl, disconnectGmail, getEmailStatus, sendTestEmail, type EmailStatus } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';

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
		const error = await disconnectGmail();
		confirmingDisconnect = false;
		note = error
			? `Disconnecting failed: ${error}`
			: 'Gmail disconnected. Sign-in codes, invitations and alerts can’t be emailed until you connect again.';
		status = await getEmailStatus();
		busy = false;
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
			<Button href={connectGmailUrl} variant={status.sender ? 'outline' : 'default'}>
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
