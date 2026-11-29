<script lang="ts">
	import { googleSignInUrl } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
</script>

<svelte:head>
	<title>Not invited · fukurō</title>
</svelte:head>

<main class="mx-auto flex min-h-svh max-w-md flex-col justify-center gap-6 p-4">
	<h1 class="text-center text-3xl font-semibold tracking-tight">🦉 fukurō</h1>
	<Card.Root>
		<Card.Header>
			<Card.Title>This account isn’t invited</Card.Title>
			<Card.Description>
				fukurō is invitation-only. If you were invited, make sure you chose the Google account
				with the email address the invitation was sent to.
			</Card.Description>
		</Card.Header>
		<Card.Footer>
			<Button href={googleSignInUrl} variant="outline">Try another account</Button>
		</Card.Footer>
	</Card.Root>
</main>
