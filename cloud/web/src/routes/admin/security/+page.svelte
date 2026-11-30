<script lang="ts">
	import { page } from '$app/state';
	import AdminSecurityPanel from '#lib/components/app/AdminSecurityPanel.svelte';

	const me = $derived(page.data.me);
	const stepUpRequired = $derived(page.url.searchParams.get('step_up') === 'required');
</script>

<svelte:head><title>Security · Admin · fukurō</title></svelte:head>
{#if stepUpRequired}
	<p class="text-sm" data-testid="step-up-required">That needs a passkey check first — verify below, then try again.</p>
{/if}
{#if me}
	<AdminSecurityPanel owner={me.name ?? me.email} />
{/if}
