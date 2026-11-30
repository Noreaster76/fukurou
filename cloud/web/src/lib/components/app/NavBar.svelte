<script lang="ts">
	// Top navigation: Visits and Profile for everyone, Admin for admins only.
	import { page } from '$app/state';
	import type { Me } from '#lib/api.js';

	let { me }: { me: Me } = $props();

	const links = $derived([
		{ href: '/', label: 'Visits', active: page.url.pathname === '/' },
		{ href: '/profile', label: 'Profile', active: page.url.pathname.startsWith('/profile') },
		...(me.role === 'admin'
			? [{ href: '/admin/users', label: 'Admin', active: page.url.pathname.startsWith('/admin') }]
			: [])
	]);
</script>

<header class="bg-background/95 sticky top-0 z-10 border-b backdrop-blur">
	<nav class="mx-auto flex max-w-2xl items-center gap-1 px-4 py-2" aria-label="Main">
		<a href="/" class="mr-auto font-semibold tracking-tight">🦉 fukurō</a>
		{#each links as link (link.href)}
			<a
				href={link.href}
				class={[
					'rounded-md px-3 py-1.5 text-sm',
					link.active ? 'bg-muted font-medium' : 'text-muted-foreground hover:bg-muted/60'
				]}
				aria-current={link.active ? 'page' : undefined}>{link.label}</a
			>
		{/each}
	</nav>
</header>
