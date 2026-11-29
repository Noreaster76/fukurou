<script lang="ts">
	// Admin-only: how much of the storage budget clips and stills use, and
	// the budget itself (oldest unpinned media are removed beyond it).
	import { getStorage, setStorageBudget, type StorageUsage } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';

	let usage = $state<StorageUsage | null>(null);
	let budgetGb = $state(10);
	let note = $state<string | null>(null);
	let busy = $state(false);

	$effect(() => {
		getStorage().then((u) => {
			usage = u;
			budgetGb = u.budget_bytes / 1e9;
		});
	});

	const gb = (bytes: number) => `${(bytes / 1e9).toFixed(bytes < 1e9 ? 2 : 1)} GB`;
	const percent = $derived(usage ? Math.min(100, (usage.used_bytes / usage.budget_bytes) * 100) : 0);

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		note = null;
		try {
			const result = await setStorageBudget(budgetGb);
			if (typeof result === 'string') note = result;
			else {
				usage = result;
				note = 'Budget saved.';
			}
		} catch (e) {
			const cancelled = e instanceof DOMException && e.name === 'NotAllowedError';
			note = cancelled ? 'Cancelled — changes need a passkey check.' : (e as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Storage</Card.Title>
		<Card.Description data-testid="storage-usage">
			{#if usage}
				{gb(usage.used_bytes)} of {gb(usage.budget_bytes)} used ({gb(usage.pinned_bytes)} pinned). Beyond the
				budget, the oldest unpinned clips and stills are removed.
			{:else}
				Checking…
			{/if}
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-3">
		{#if usage}
			<div class="bg-muted h-2 overflow-hidden rounded-full" role="presentation">
				<div class="bg-primary h-full" style:width="{percent}%"></div>
			</div>
			{#if usage.pinned_bytes > usage.budget_bytes}
				<p class="text-destructive text-sm">
					Pinned items alone exceed the budget; unpin some or raise the budget.
				</p>
			{/if}
		{/if}
		<form class="flex items-end gap-2" onsubmit={save}>
			<div class="flex flex-col gap-1.5">
				<Label for="budget-gb">Budget (GB)</Label>
				<Input id="budget-gb" type="number" min="1" max="1000" step="1" class="w-28" bind:value={budgetGb} />
			</div>
			<Button type="submit" variant="secondary" disabled={busy}>Save</Button>
		</form>
		{#if note}
			<p class="text-sm" data-testid="storage-note">{note}</p>
		{/if}
	</Card.Content>
</Card.Root>
