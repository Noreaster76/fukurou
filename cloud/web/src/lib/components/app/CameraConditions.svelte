<script lang="ts">
	// A camera's local time (ticking) and current weather, in one line:
	// "🕘 9:42 PM at the camera · 🌧️ 41°F (5°C), light rain".
	// Reusable: the About pop-up uses it, and the Visits page could too.
	import { getConditions, type Conditions } from '#lib/api.js';
	import { describeWeather, formatTemperature } from '#lib/weather.js';

	let { cameraId }: { cameraId: number } = $props();

	let conditions = $state<Conditions | null>(null);
	let now = $state(new Date());

	$effect(() => {
		const id = cameraId;
		const load = () =>
			getConditions(id)
				.then((c) => {
					if (cameraId === id) conditions = c;
				})
				.catch(() => {});
		load();
		// Weather changes slowly (and the server caches for 10 minutes).
		const refresh = setInterval(load, 10 * 60_000);
		const tick = setInterval(() => (now = new Date()), 10_000);
		return () => {
			clearInterval(refresh);
			clearInterval(tick);
		};
	});

	const time = $derived.by(() => {
		if (!conditions) return null;
		try {
			const opts: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit', timeZone: conditions.timezone };
			const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
			// Say which zone, if it isn't the viewer's own.
			if (here !== conditions.timezone) opts.timeZoneName = 'short';
			return now.toLocaleTimeString([], opts);
		} catch {
			return null; // unknown time zone
		}
	});
	const weather = $derived(
		conditions?.weather
			? {
					...describeWeather(conditions.weather.weather_code, conditions.weather.is_day, now),
					temperature: formatTemperature(conditions.weather.temperature_c)
				}
			: null
	);
</script>

{#if time}
	<p class="text-muted-foreground flex flex-wrap items-center gap-x-3 gap-y-1 text-sm" data-testid="camera-conditions">
		<span>🕘 <span class="text-foreground">{time}</span> at the camera</span>
		{#if weather}
			<span>
				{#if weather.iconLabel}
					<span role="img" aria-label={weather.iconLabel} title={weather.iconLabel}>{weather.icon}</span>
				{:else}
					<span aria-hidden="true">{weather.icon}</span>
				{/if}
				<span class="text-foreground">{weather.temperature}</span>{weather.text ? `, ${weather.text}` : ''}
			</span>
		{/if}
	</p>
{/if}
