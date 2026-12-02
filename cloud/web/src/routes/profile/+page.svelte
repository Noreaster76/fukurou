<script lang="ts">
	// Everyone's own page: name, alerts, sign out.
	import { page } from '$app/state';
	import { goto, invalidateAll } from '$app/navigation';
	import { signOut, updateName } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import AlertsPanel from '#lib/components/app/AlertsPanel.svelte';
	import SharesPanel from '#lib/components/app/SharesPanel.svelte';
	import AppearanceCard from '#lib/components/app/AppearanceCard.svelte';

	const me = $derived(page.data.me);
	let name = $state('');
	let note = $state<string | null>(null);

	$effect(() => {
		if (me) name = me.name ?? '';
	});

	$effect(() => {
		if (!page.data.me) goto('/');
	});

	async function saveName(event: SubmitEvent) {
		event.preventDefault();
		const error = await updateName(name);
		note = error ?? 'Saved.';
		await invalidateAll();
	}

	async function handleSignOut() {
		await signOut();
		await invalidateAll();
		await goto('/');
	}
</script>

<svelte:head>
	<title>Profile · fukurō</title>
</svelte:head>

{#if me}
	<main class="mx-auto flex max-w-2xl flex-col gap-6 p-4 py-6">
		<Card.Root>
			<Card.Header>
				<Card.Title>Profile</Card.Title>
				<Card.Description data-testid="signed-in-as">
					Signed in as {me.email}{me.role === 'admin' ? ' (admin)' : ''}
				</Card.Description>
			</Card.Header>
			<Card.Content>
				<form class="flex items-end gap-2" onsubmit={saveName}>
					<div class="flex flex-1 flex-col gap-1.5">
						<Label for="display-name">Display name</Label>
						<Input id="display-name" maxlength={80} placeholder="How others see you" bind:value={name} />
					</div>
					<Button type="submit" variant="secondary">Save</Button>
				</form>
				{#if note}<p class="mt-2 text-sm" data-testid="profile-note">{note}</p>{/if}
			</Card.Content>
			<Card.Footer>
				<Button variant="outline" onclick={handleSignOut}>Sign out</Button>
			</Card.Footer>
		</Card.Root>
		<AlertsPanel />
		<SharesPanel />
		<AppearanceCard />
		<footer class="text-muted-foreground text-center text-xs">
			<a class="underline" href="/privacy">Privacy: what fukurō stores</a>
		</footer>
	</main>
{/if}
