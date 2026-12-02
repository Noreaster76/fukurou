<script lang="ts">
	// The admin area: Users, Storage, Email, Security. Admins only.
	import { page } from '$app/state';
	import * as Card from '#lib/components/ui/card/index.js';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	const tabs = [
		{ href: '/admin/users', label: 'Users' },
		{ href: '/admin/camera', label: 'Camera' },
		{ href: '/admin/sharing', label: 'Sharing' },
		{ href: '/admin/storage', label: 'Storage' },
		{ href: '/admin/email', label: 'Email' },
		{ href: '/admin/security', label: 'Security' }
	];
</script>

<main class="mx-auto flex max-w-2xl flex-col gap-6 p-4 py-6">
	{#if page.data.me?.role !== 'admin'}
		<Card.Root>
			<Card.Header>
				<Card.Title>Admins only</Card.Title>
				<Card.Description>This part of fukurō is for its admins.</Card.Description>
			</Card.Header>
		</Card.Root>
	{:else}
		<nav class="flex flex-wrap gap-1 border-b pb-2" aria-label="Admin">
			{#each tabs as tab (tab.href)}
				{@const active = page.url.pathname.startsWith(tab.href)}
				<a
					href={tab.href}
					class={['rounded-md px-3 py-1.5 text-sm', active ? 'bg-muted font-medium' : 'text-muted-foreground hover:bg-muted/60']}
					aria-current={active ? 'page' : undefined}>{tab.label}</a
				>
			{/each}
		</nav>
		{@render children()}
	{/if}
</main>
