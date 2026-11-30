<script lang="ts">
	import './layout.css';
	import NavBar from '#lib/components/app/NavBar.svelte';
	import type { LayoutProps } from './$types';

	let { data, children }: LayoutProps = $props();
</script>

{#if data.me}
	<NavBar me={data.me} />
{/if}
{@render children()}
