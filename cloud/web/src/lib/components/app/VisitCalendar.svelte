<script lang="ts">
	// Browse visits by date: a month calendar marking the days that have
	// visits (with how many), and for the chosen day an hour-by-hour strip.
	// Everything is in the viewer's own time zone. Picking a day or hour
	// sets `range`, which the visit list follows.
	import { visitTimes } from '#lib/api.js';

	export type Range = { after: string; before: string; label: string };
	let {
		range = $bindable<Range | null>(null),
		animalsOnly = false
	}: { range?: Range | null; animalsOnly?: boolean } = $props();

	const startOfMonth = (d: Date) => new Date(d.getFullYear(), d.getMonth(), 1);
	const addMonths = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth() + n, 1);
	const dayKey = (d: Date) => `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()}`;

	let month = $state(startOfMonth(new Date()));
	let times = $state<Date[]>([]);
	let failed = $state(false);
	let day = $state<Date | null>(null);
	let hour = $state<number | null>(null);

	$effect(() => {
		const from = month;
		const only = animalsOnly;
		failed = false;
		visitTimes(from, addMonths(from, 1), only)
			.then((t) => {
				if (from === month) times = t;
			})
			.catch(() => (failed = true));
	});

	const perDay = $derived.by(() => {
		const counts = new Map<string, number>();
		for (const t of times) counts.set(dayKey(t), (counts.get(dayKey(t)) ?? 0) + 1);
		return counts;
	});

	const perHour = $derived.by(() => {
		const counts = Array<number>(24).fill(0);
		if (day) for (const t of times) if (dayKey(t) === dayKey(day)) counts[t.getHours()]++;
		return counts;
	});
	const busiest = $derived(Math.max(1, ...perHour));

	// The month as weeks: leading blanks, then each day.
	const cells = $derived.by(() => {
		const out: (Date | null)[] = Array(month.getDay()).fill(null);
		const days = new Date(month.getFullYear(), month.getMonth() + 1, 0).getDate();
		for (let d = 1; d <= days; d++) out.push(new Date(month.getFullYear(), month.getMonth(), d));
		return out;
	});
	const weekdays = Array.from({ length: 7 }, (_, i) =>
		new Date(2026, 10, 1 + i).toLocaleDateString([], { weekday: 'narrow' })
	); // 2026-11-01 is a Sunday
	const isCurrentMonth = $derived(month.getTime() === startOfMonth(new Date()).getTime());
	const monthName = $derived(month.toLocaleDateString([], { month: 'long', year: 'numeric' }));
	const dayName = (d: Date) => d.toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric' });
	const hourName = (h: number) =>
		new Date(2026, 0, 1, h).toLocaleTimeString([], { hour: 'numeric' }).replace(':00', '');

	function apply() {
		if (!day) {
			range = null;
			return;
		}
		const y = day.getFullYear(), m = day.getMonth(), d = day.getDate();
		const [from, to] =
			hour === null ? [new Date(y, m, d), new Date(y, m, d + 1)] : [new Date(y, m, d, hour), new Date(y, m, d, hour + 1)];
		range = {
			after: from.toISOString(),
			before: to.toISOString(),
			label: hour === null ? dayName(day) : `${dayName(day)}, ${hourName(hour)}–${hourName((hour + 1) % 24)}`
		};
	}

	function pickDay(d: Date) {
		day = day && dayKey(day) === dayKey(d) ? null : d;
		hour = null;
		apply();
	}

	function pickHour(h: number) {
		hour = hour === h ? null : h;
		apply();
	}

	export function clear() {
		day = null;
		hour = null;
		apply();
	}
</script>

<div class="flex flex-col gap-3" data-testid="visit-calendar">
	<div class="flex items-center justify-between">
		<button
			type="button"
			class="hover:bg-muted rounded-md px-3 py-1"
			aria-label="Previous month"
			onclick={() => (month = addMonths(month, -1))}>‹</button
		>
		<span class="font-medium" data-testid="calendar-month">{monthName}</span>
		<button
			type="button"
			class="hover:bg-muted rounded-md px-3 py-1 disabled:opacity-30"
			aria-label="Next month"
			disabled={isCurrentMonth}
			onclick={() => (month = addMonths(month, 1))}>›</button
		>
	</div>

	<div class="grid grid-cols-7 gap-1 text-center text-sm" role="grid" aria-label={monthName}>
		{#each weekdays as w, i (i)}
			<span class="text-muted-foreground text-xs">{w}</span>
		{/each}
		{#each cells as d, i (i)}
			{#if d}
				{@const count = perDay.get(dayKey(d)) ?? 0}
				{@const selected = day !== null && dayKey(day) === dayKey(d)}
				<button
					type="button"
					class={[
						'flex h-12 flex-col items-center justify-center rounded-md leading-tight',
						selected
							? 'bg-primary text-primary-foreground'
							: count
								? 'bg-muted hover:bg-muted/70 font-medium'
								: 'text-muted-foreground/50'
					]}
					disabled={count === 0}
					aria-pressed={selected}
					aria-label={`${dayName(d)}: ${count === 0 ? 'no visits' : count === 1 ? '1 visit' : `${count} visits`}`}
					data-testid="calendar-day"
					onclick={() => pickDay(d)}
				>
					{d.getDate()}
					{#if count}<span class="text-[0.65rem] opacity-80">{count}</span>{/if}
				</button>
			{:else}
				<span></span>
			{/if}
		{/each}
	</div>
	{#if failed}
		<p class="text-destructive text-sm">Couldn’t load the calendar.</p>
	{/if}

	{#if day}
		<div class="flex flex-col gap-1">
			<span class="text-muted-foreground text-xs">Visits by hour — pick one to narrow down</span>
			<div class="flex h-14 items-end gap-px" data-testid="hour-strip">
				{#each perHour as count, h (h)}
					<button
						type="button"
						class={[
							'flex h-full flex-1 items-end rounded-sm',
							hour === h ? 'bg-primary/20' : count ? 'hover:bg-muted' : ''
						]}
						disabled={count === 0}
						aria-pressed={hour === h}
						aria-label={`${hourName(h)}: ${count === 1 ? '1 visit' : `${count} visits`}`}
						title={`${hourName(h)}: ${count === 1 ? '1 visit' : `${count} visits`}`}
						onclick={() => pickHour(h)}
					>
						<span
							class={['w-full rounded-sm', hour === h ? 'bg-primary' : count ? 'bg-primary/60' : 'bg-muted']}
							style:height={count ? `${Math.max(15, (count / busiest) * 100)}%` : '3px'}
						></span>
					</button>
				{/each}
			</div>
			<div class="text-muted-foreground flex justify-between text-[0.65rem]">
				<span>{hourName(0)}</span><span>{hourName(6)}</span><span>{hourName(12)}</span><span>{hourName(18)}</span><span
					>{hourName(0)}</span
				>
			</div>
		</div>
	{/if}
</div>
