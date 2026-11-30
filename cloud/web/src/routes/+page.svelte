<script lang="ts">
	// Visits for signed-in people; the sign-in card otherwise.
	import { page } from '$app/state';
	import { invalidateAll } from '$app/navigation';
	import { googleSignInUrl } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Separator } from '#lib/components/ui/separator/index.js';
	import EmailCodeSignIn from '#lib/components/app/EmailCodeSignIn.svelte';
	import VisitList from '#lib/components/app/VisitList.svelte';

	const me = $derived(page.data.me);

	// Set by the server when a Google sign-in didn't complete.
	const signinMessages: Record<string, string> = {
		cancelled: 'Sign-in was cancelled.',
		failed: 'Sign-in failed. Please try again.',
		'unverified-email': 'That Google account’s email address isn’t verified.'
	};
	const signinMessage = $derived(signinMessages[page.url.searchParams.get('signin') ?? ''] ?? null);
</script>

<svelte:head>
	<title>fukurō</title>
</svelte:head>

{#if page.data.failed}
	<main class="mx-auto flex min-h-svh max-w-md flex-col justify-center gap-6 p-4">
		<Card.Root>
			<Card.Content>
				<p data-testid="load-error">Couldn’t reach the server. Please reload the page.</p>
			</Card.Content>
		</Card.Root>
	</main>
{:else if me}
	<main class="mx-auto flex max-w-2xl flex-col gap-6 p-4 py-6">
		<VisitList />
	</main>
{:else}
	<main class="mx-auto flex min-h-svh max-w-md flex-col justify-center gap-6 p-4">
		<h1 class="text-center text-3xl font-semibold tracking-tight">🦉 fukurō</h1>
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
				<EmailCodeSignIn onSignedIn={() => invalidateAll()} />
			</Card.Content>
		</Card.Root>
		<footer class="text-muted-foreground text-center text-xs">
			<a class="underline" href="/privacy">Privacy</a>
		</footer>
	</main>
{/if}
