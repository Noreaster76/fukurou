<script lang="ts">
	// Admin: who can use fukurō. Listing is free; every change asks for a
	// passkey check first (if this session isn't unlocked yet).
	import {
		deactivateUser,
		getMe,
		inviteUser,
		listUsers,
		reactivateUser,
		setUserRole,
		type AdminUser,
		type Me
	} from '#lib/api.js';
	import { ago } from '#lib/time.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';

	let me = $state<Me | null | 'loading'>('loading');
	let users = $state<AdminUser[]>([]);
	let note = $state<{ text: string; error: boolean } | null>(null);
	let busy = $state(false);

	// Invite form
	let email = $state('');
	let role = $state<'viewer' | 'admin'>('viewer');
	let sendEmail = $state(true);

	// Two-click confirmation for deactivating: which user is armed.
	let confirmingDeactivate = $state<number | null>(null);

	async function load() {
		users = await listUsers();
	}

	$effect(() => {
		getMe().then(async (m) => {
			me = m;
			if (m?.role === 'admin') await load();
		});
	});

	async function act(action: () => Promise<string | null>, success: string) {
		busy = true;
		note = null;
		try {
			const error = await action();
			note = error ? { text: error, error: true } : { text: success, error: false };
			await load();
		} catch (e) {
			const cancelled = e instanceof DOMException && e.name === 'NotAllowedError';
			note = { text: cancelled ? 'Cancelled — changes need a passkey check.' : (e as Error).message, error: true };
		} finally {
			busy = false;
		}
	}

	async function invite(event: SubmitEvent) {
		event.preventDefault();
		const address = email.trim();
		let emailed = false;
		await act(async () => {
			const result = await inviteUser(address, role, sendEmail);
			emailed = result.emailed;
			if (!result.error) email = '';
			return result.error;
		}, `Invited ${address}.`);
		// Say whether the invitation email actually went out.
		if (note && !note.error && sendEmail) {
			note = emailed
				? { text: `Invited ${address} — invitation emailed.`, error: false }
				: { text: `Invited ${address}, but the invitation email couldn’t be sent. Let them know directly.`, error: true };
		}
	}

	function deactivate(user: AdminUser) {
		if (confirmingDeactivate !== user.id) {
			confirmingDeactivate = user.id;
			return;
		}
		confirmingDeactivate = null;
		act(() => deactivateUser(user.id), `${user.email} no longer has access.`);
	}

	function status(user: AdminUser): string {
		if (user.deactivated_at) return `Deactivated ${ago(user.deactivated_at)}`;
		if (user.last_active_at) return `Active ${ago(user.last_active_at)}`;
		return `Invited ${ago(user.created_at)}${user.invited_by ? ` by ${user.invited_by}` : ''} · hasn’t signed in yet`;
	}
</script>

<svelte:head>
	<title>Users · fukurō</title>
</svelte:head>

<main class="mx-auto flex min-h-svh max-w-2xl flex-col gap-6 p-4 py-8">
	<div class="flex items-center justify-between">
		<h1 class="text-2xl font-semibold tracking-tight">🦉 Users</h1>
		<a class="text-sm underline" href="/">← Home</a>
	</div>

	{#if me === 'loading'}
		<p class="text-muted-foreground">Loading…</p>
	{:else if me?.role !== 'admin'}
		<Card.Root>
			<Card.Header>
				<Card.Title>Admins only</Card.Title>
				<Card.Description>This page is for fukurō’s admins.</Card.Description>
			</Card.Header>
		</Card.Root>
	{:else}
		<Card.Root>
			<Card.Header>
				<Card.Title>Invite someone</Card.Title>
				<Card.Description>
					They’ll sign in with Google using this address, or with a code sent to it.
				</Card.Description>
			</Card.Header>
			<Card.Content>
				<form class="flex flex-col gap-3" onsubmit={invite}>
					<div class="flex flex-col gap-1.5">
						<Label for="invite-email">Email address</Label>
						<Input id="invite-email" type="email" required placeholder="name@example.com" bind:value={email} />
					</div>
					<div class="flex flex-wrap items-center gap-4">
						<label class="flex items-center gap-2 text-sm">
							Role
							<select
								class="border-input bg-background rounded-md border px-2 py-1"
								bind:value={role}
								aria-label="Role"
							>
								<option value="viewer">Viewer</option>
								<option value="admin">Admin</option>
							</select>
						</label>
						<label class="flex items-center gap-2 text-sm">
							<input type="checkbox" bind:checked={sendEmail} />
							Email them an invitation
						</label>
					</div>
					<Button type="submit" disabled={busy} class="self-start">Invite</Button>
				</form>
			</Card.Content>
		</Card.Root>

		{#if note}
			<p class={['text-sm', note.error && 'text-destructive']} data-testid="users-note">{note.text}</p>
		{/if}

		<ul class="flex flex-col gap-3" data-testid="user-list">
			{#each users as user (user.id)}
				{@const self = user.id === me.id}
				<li
					class={['bg-card rounded-xl border p-4', user.deactivated_at && 'opacity-60']}
					data-testid="user-row"
					data-email={user.email}
				>
					<div class="flex flex-wrap items-baseline justify-between gap-2">
						<div class="flex flex-col">
							<span class="font-medium">{user.name ?? user.email}{self ? ' (you)' : ''}</span>
							{#if user.name}<span class="text-muted-foreground text-sm">{user.email}</span>{/if}
						</div>
						<span
							class={[
								'rounded-full px-2 py-0.5 text-xs font-medium',
								user.role === 'admin' ? 'bg-primary text-primary-foreground' : 'bg-muted'
							]}>{user.role}</span
						>
					</div>
					<p class="text-muted-foreground mt-1 text-sm" data-testid="user-status">{status(user)}</p>
					<div class="mt-3 flex flex-wrap gap-2">
						{#if !user.deactivated_at}
							<Button
								size="sm"
								variant="outline"
								disabled={busy}
								onclick={() => {
									const next = user.role === 'admin' ? 'viewer' : 'admin';
									act(() => setUserRole(user.id, next), `${user.email} is now ${next === 'admin' ? 'an admin' : 'a viewer'}.`);
								}}
							>
								{user.role === 'admin' ? 'Make viewer' : 'Make admin'}
							</Button>
							{#if !self}
								<Button
									size="sm"
									variant={confirmingDeactivate === user.id ? 'destructive' : 'ghost'}
									disabled={busy}
									onclick={() => deactivate(user)}
								>
									{confirmingDeactivate === user.id ? 'Really remove access?' : 'Deactivate'}
								</Button>
							{/if}
						{:else}
							<Button
								size="sm"
								variant="outline"
								disabled={busy}
								onclick={() => act(() => reactivateUser(user.id), `${user.email} has access again.`)}
							>
								Reactivate
							</Button>
						{/if}
					</div>
				</li>
			{/each}
		</ul>
	{/if}
</main>
