<script lang="ts">
	// Rendered "About this camera" text, shared by the pop-up and the admin
	// preview so both look exactly alike.
	import { renderAbout, type AboutPhoto } from '#lib/markdown.js';

	let { markdown, photos }: { markdown: string; photos: AboutPhoto[] } = $props();
	const html = $derived(renderAbout(markdown, photos));
</script>

<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized by DOMPurify in renderAbout -->
<div class="about-prose" data-testid="about-content">{@html html}</div>

<style>
	.about-prose {
		line-height: 1.6;
		overflow-wrap: anywhere;
	}
	.about-prose :global(> * + *) {
		margin-top: 0.75rem;
	}
	.about-prose :global(h1),
	.about-prose :global(h2),
	.about-prose :global(h3) {
		font-weight: 600;
		line-height: 1.3;
		margin-top: 1.25rem;
	}
	.about-prose :global(h1) {
		font-size: 1.35rem;
	}
	.about-prose :global(h2) {
		font-size: 1.15rem;
	}
	.about-prose :global(h3) {
		font-size: 1rem;
	}
	.about-prose :global(a) {
		text-decoration: underline;
	}
	.about-prose :global(ul) {
		list-style: disc;
		padding-left: 1.5rem;
	}
	.about-prose :global(ol) {
		list-style: decimal;
		padding-left: 1.5rem;
	}
	.about-prose :global(img) {
		display: block;
		max-width: 100%;
		max-height: 60svh;
		margin: 0.75rem auto;
		border-radius: 0.5rem;
	}
	.about-prose :global(blockquote) {
		border-left: 3px solid var(--border);
		padding-left: 0.75rem;
		color: var(--muted-foreground);
	}
	.about-prose :global(code) {
		font-size: 0.9em;
		background: var(--muted);
		padding: 0.1rem 0.3rem;
		border-radius: 0.25rem;
	}
	.about-prose :global(hr) {
		border-color: var(--border);
	}
</style>
