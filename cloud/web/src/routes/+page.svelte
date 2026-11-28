<script lang="ts">
	// Placeholder home page for the skeleton: shows whether the server and its
	// database are reachable. Replaced by the visit list in phase 2.
	let status = $state<'checking' | 'ok' | 'down'>('checking');

	$effect(() => {
		fetch('/healthz')
			.then((r) => (status = r.ok ? 'ok' : 'down'))
			.catch(() => (status = 'down'));
	});
</script>

<svelte:head>
	<title>fukurō</title>
</svelte:head>

<main>
	<h1>🦉 fukurō</h1>
	<p data-testid="server-status">
		{#if status === 'checking'}
			Checking server…
		{:else if status === 'ok'}
			Server and database are up.
		{:else}
			Server unavailable.
		{/if}
	</p>
</main>

<style>
	main {
		max-width: 40rem;
		margin: 3rem auto;
		padding: 0 1rem;
		font-family: system-ui, sans-serif;
	}
</style>
