<script lang="ts">
	// Light, dark, or follow the device — remembered on this device. Each
	// choice says in plain words what it does.
	import { getTheme, setTheme, type Theme } from '#lib/theme.js';
	import * as Card from '#lib/components/ui/card/index.js';

	let theme = $state<Theme>(getTheme());
	const options: { value: Theme; label: string; explain: string }[] = [
		{
			value: 'system',
			label: 'Match this device',
			explain: 'Follows this phone or computer’s own setting. Many switch to dark in the evening; fukurō will too.'
		},
		{ value: 'light', label: 'Always light', explain: 'Dark text on a white background, at any time of day.' },
		{
			value: 'dark',
			label: 'Always dark',
			explain: 'Light text on a dark background, at any time of day. Easier on the eyes at night.'
		}
	];
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Appearance</Card.Title>
		<Card.Description>
			Choose how fukurō looks: light (white background) or dark (black background). Your choice is remembered on this
			device only.
		</Card.Description>
	</Card.Header>
	<Card.Content>
		<fieldset class="flex flex-col gap-2">
			<legend class="sr-only">Theme</legend>
			{#each options as o (o.value)}
				<label
					class={[
						'flex cursor-pointer items-start gap-3 rounded-lg border p-3',
						theme === o.value ? 'border-primary bg-muted' : 'hover:bg-muted/50'
					]}
				>
					<input
						type="radio"
						name="theme"
						class="mt-1"
						value={o.value}
						checked={theme === o.value}
						onchange={() => {
							theme = o.value;
							setTheme(o.value);
						}}
					/>
					<span class="flex flex-col">
						<span class="text-sm font-medium">{o.label}</span>
						<span class="text-muted-foreground text-sm">{o.explain}</span>
					</span>
				</label>
			{/each}
		</fieldset>
	</Card.Content>
</Card.Root>
