<script lang="ts">
	import { page } from '$app/state';
	import AdminEmailPanel from '#lib/components/app/AdminEmailPanel.svelte';

	// Set by the server after a "Connect Gmail" round trip.
	const messages: Record<string, string> = {
		connected: 'Gmail connected. Send yourself a test email to check it.',
		failed: 'Connecting Gmail didn’t complete. Please try again.'
	};
	const message = $derived(messages[page.url.searchParams.get('gmail') ?? ''] ?? null);
</script>

<svelte:head><title>Email · Admin · fukurō</title></svelte:head>
{#if message}
	<p class="text-sm" data-testid="gmail-message">{message}</p>
{/if}
<AdminEmailPanel />
