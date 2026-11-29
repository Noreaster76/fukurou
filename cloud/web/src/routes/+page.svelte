<script lang="ts">
	import { page } from '$app/state';
	import { getMe, signOut, googleSignInUrl, type Me } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Separator } from '#lib/components/ui/separator/index.js';
	import EmailCodeSignIn from '#lib/components/app/EmailCodeSignIn.svelte';
	import AdminEmailPanel from '#lib/components/app/AdminEmailPanel.svelte';
	import AdminSecurityPanel from '#lib/components/app/AdminSecurityPanel.svelte';
	import VisitList from '#lib/components/app/VisitList.svelte';
	import AdminStoragePanel from '#lib/components/app/AdminStoragePanel.svelte';
	import AlertsPanel from '#lib/components/app/AlertsPanel.svelte';

	// 'loading' until we know whether anyone is signed in.
	let me = $state<Me | null | 'loading'>('loading');
	let failed = $state(false);

	$effect(() => {
		getMe()
			.then((m) => (me = m))
			.catch(() => (failed = true));
	});

	async function handleSignOut() {
		await signOut();
		me = null;
	}

	// Set by the server when a Google sign-in didn't complete.
	const signinMessages: Record<string, string> = {
		cancelled: 'Sign-in was cancelled.',
		failed: 'Sign-in failed. Please try again.',
		'unverified-email': 'That Google account’s email address isn’t verified.'
	};
	const signinMessage = $derived(signinMessages[page.url.searchParams.get('signin') ?? ''] ?? null);

	// Set by the server after an admin's "Connect Gmail" round trip.
	const gmailMessages: Record<string, string> = {
		connected: 'Gmail connected. Send yourself a test email to check it.',
		failed: 'Connecting Gmail didn’t complete. Please try again.'
	};
	const gmailMessage = $derived(
		page.url.searchParams.get('step_up') === 'required'
			? 'That needs a passkey check first — use “Admin security” below.'
			: (gmailMessages[page.url.searchParams.get('gmail') ?? ''] ?? null)
	);

	let securityPanel = $state<{ refresh: () => Promise<void> }>();
</script>

<svelte:head>
	<title>fukurō</title>
</svelte:head>

<!-- Signed in: a wider column from the top (the visit list scrolls).
     Otherwise: a narrow, vertically centered card. -->
<main
	class={[
		'mx-auto flex min-h-svh flex-col gap-6 p-4',
		me && me !== 'loading' ? 'max-w-2xl py-8' : 'max-w-md justify-center'
	]}
>
	<h1 class="text-center text-3xl font-semibold tracking-tight">🦉 fukurō</h1>

	{#if failed}
		<Card.Root>
			<Card.Content>
				<p data-testid="load-error">Couldn’t reach the server. Please reload the page.</p>
			</Card.Content>
		</Card.Root>
	{:else if me === 'loading'}
		<p class="text-muted-foreground text-center">Loading…</p>
	{:else if me}
		<Card.Root>
			<Card.Header>
				<Card.Title>Welcome{me.name ? `, ${me.name}` : ''}</Card.Title>
				<Card.Description data-testid="signed-in-as">
					Signed in as {me.email}{me.role === 'admin' ? ' (admin)' : ''}
				</Card.Description>
			</Card.Header>
			<Card.Footer class="flex flex-wrap gap-2">
				{#if me.role === 'admin'}
					<Button href="/admin/users" variant="secondary">Manage users</Button>
				{/if}
				<Button variant="outline" onclick={handleSignOut}>Sign out</Button>
			</Card.Footer>
		</Card.Root>
		<VisitList />
		<AlertsPanel />
		{#if me.role === 'admin'}
			{#if gmailMessage}
				<p class="text-center text-sm" data-testid="gmail-message">{gmailMessage}</p>
			{/if}
			<AdminStoragePanel />
			<AdminEmailPanel onSteppedUp={() => securityPanel?.refresh()} />
			<AdminSecurityPanel bind:this={securityPanel} owner={me.name ?? me.email} />
		{/if}
	{:else}
		<Card.Root>
			<Card.Header>
				<Card.Title>Sign in</Card.Title>
				<Card.Description>Access is by invitation only.</Card.Description>
			</Card.Header>
			<Card.Content class="flex flex-col gap-3">
				{#if signinMessage}
					<p class="text-destructive text-sm" data-testid="signin-message">{signinMessage}</p>
				{/if}
				<Button href={googleSignInUrl} class="w-full">Sign in with Google</Button>
				<Separator class="my-2" />
				<EmailCodeSignIn onSignedIn={(m) => (me = m)} />
			</Card.Content>
		</Card.Root>
	{/if}
	<footer class="text-muted-foreground text-center text-xs">
		<a class="underline" href="/privacy">Privacy</a>
	</footer>
</main>
