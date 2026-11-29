<script lang="ts">
	// Two-step sign-in by emailed code: ask for the address, then the code.
	import { requestEmailCode, verifyEmailCode, type Me } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';

	let { onSignedIn }: { onSignedIn: (me: Me) => void } = $props();

	let step = $state<'email' | 'code'>('email');
	let email = $state('');
	let code = $state('');
	let busy = $state(false);
	let message = $state<string | null>(null);

	async function sendCode(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		message = null;
		try {
			const { rateLimited } = await requestEmailCode(email);
			if (rateLimited) {
				message = 'Too many attempts. Please wait a few minutes.';
			} else {
				step = 'code';
			}
		} catch {
			message = 'Couldn’t send a code. Please try again.';
		} finally {
			busy = false;
		}
	}

	async function checkCode(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		message = null;
		try {
			const result = await verifyEmailCode(email, code);
			if (typeof result === 'string') message = result;
			else onSignedIn(result);
		} catch {
			message = 'Something went wrong. Please try again.';
		} finally {
			busy = false;
		}
	}
</script>

{#if step === 'email'}
	<form class="flex flex-col gap-2" onsubmit={sendCode}>
		<Label for="signin-email">No Google account? Get a code by email</Label>
		<div class="flex gap-2">
			<Input
				id="signin-email"
				type="email"
				autocomplete="email"
				placeholder="you@example.com"
				required
				bind:value={email}
			/>
			<Button type="submit" variant="secondary" disabled={busy}>Email me a code</Button>
		</div>
	</form>
{:else}
	<form class="flex flex-col gap-2" onsubmit={checkCode}>
		<p class="text-sm" data-testid="code-sent">
			If <strong>{email}</strong> is invited, a 6-digit code is on its way. It expires in 10 minutes.
		</p>
		<Label for="signin-code">Code</Label>
		<div class="flex gap-2">
			<Input
				id="signin-code"
				inputmode="numeric"
				autocomplete="one-time-code"
				pattern="[0-9 ]*"
				maxlength={7}
				placeholder="123456"
				required
				bind:value={code}
			/>
			<Button type="submit" disabled={busy}>Sign in</Button>
		</div>
		<button
			type="button"
			class="text-muted-foreground self-start text-sm underline"
			onclick={() => ((step = 'email'), (code = ''), (message = null))}
		>
			Use a different address
		</button>
	</form>
{/if}
{#if message}
	<p class="text-destructive text-sm" data-testid="code-message">{message}</p>
{/if}
