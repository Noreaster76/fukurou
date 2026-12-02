<script lang="ts">
	// Light, dark, or follow the device — remembered on this device.
	import { getTheme, setTheme, type Theme } from '#lib/theme.js';
	import * as Card from '#lib/components/ui/card/index.js';

	let theme = $state<Theme>(getTheme());
	const options: [Theme, string][] = [
		['system', 'Match this device'],
		['light', 'Light'],
		['dark', 'Dark']
	];
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Appearance</Card.Title>
		<Card.Description>Remembered on this device.</Card.Description>
	</Card.Header>
	<Card.Content>
		<div class="bg-muted inline-flex flex-wrap gap-1 rounded-lg p-1" role="radiogroup" aria-label="Theme">
			{#each options as [value, label] (value)}
				<button
					type="button"
					role="radio"
					aria-checked={theme === value}
					class={[
						'rounded-md px-3 py-1.5 text-sm',
						theme === value ? 'bg-background font-medium shadow-sm' : 'text-muted-foreground hover:text-foreground'
					]}
					onclick={() => {
						theme = value;
						setTheme(value);
					}}
				>
					{label}
				</button>
			{/each}
		</div>
	</Card.Content>
</Card.Root>
