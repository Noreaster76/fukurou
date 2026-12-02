<script lang="ts">
	// A share link: one clip or still, for anyone with the link (no sign-in).
	import { page } from '$app/state';
	import { openShare, type SharedItem } from '#lib/api.js';
	import { Button } from '#lib/components/ui/button/index.js';

	let item = $state<SharedItem | null | 'loading'>('loading');
	let failed = $state(false);

	$effect(() => {
		openShare(page.params.token ?? '')
			.then((i) => (item = i))
			.catch(() => (failed = true));
	});

	const when = (i: SharedItem) => {
		try {
			return new Date(i.captured_at).toLocaleString([], {
				weekday: 'long',
				month: 'long',
				day: 'numeric',
				hour: 'numeric',
				minute: '2-digit',
				timeZone: i.timezone,
				timeZoneName: 'short'
			});
		} catch {
			return new Date(i.captured_at).toLocaleString();
		}
	};
	const label = { arrival_clip: 'An arrival', departure_clip: 'A departure', still: 'A moment' } as const;
</script>

<svelte:head>
	<title>{item && item !== 'loading' ? `${item.camera} · fukurō` : 'fukurō'}</title>
	<meta name="robots" content="noindex" />
</svelte:head>

<main class="mx-auto flex min-h-svh max-w-3xl flex-col gap-4 p-4 py-8">
	<p class="text-muted-foreground text-sm">🦉 Shared from fukurō</p>
	{#if failed}
		<p class="text-destructive">Couldn’t load this. Please try again.</p>
	{:else if item === 'loading'}
		<p class="text-muted-foreground">Loading…</p>
	{:else if item === null}
		<h1 class="text-2xl font-semibold tracking-tight" data-testid="share-gone">This link has expired or been turned off.</h1>
		<p class="text-muted-foreground">Ask the person who sent it for a new one.</p>
	{:else}
		<h1 class="text-2xl font-semibold tracking-tight" data-testid="share-title">
			{label[item.kind]} at {item.camera}
		</h1>
		<p class="text-muted-foreground">{when(item)}</p>
		{#if item.content_type.startsWith('video/')}
			<!-- svelte-ignore a11y_media_has_caption -->
			<video class="aspect-video w-full rounded-lg bg-black" src={item.url} controls playsinline preload="metadata"
			></video>
		{:else}
			<img class="w-full rounded-lg" src={item.url} alt={`${item.camera}, ${when(item)}`} />
		{/if}
		<div class="flex flex-wrap items-center gap-3">
			<Button href={item.download_url} download={item.filename}>Download</Button>
			<span class="text-muted-foreground text-sm">
				This link works until {new Date(item.expires_at).toLocaleDateString([], { month: 'long', day: 'numeric' })}.
			</span>
		</div>
	{/if}
</main>
