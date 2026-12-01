<script lang="ts">
	// Admin: the "About this camera" text (Markdown) and photos of the box.
	// Photos go inline with ![description](photo:<id>) — "Insert" adds that
	// at the cursor. The preview is exactly what viewers will see.
	import {
		deleteAboutPhoto,
		getAbout,
		getCameras,
		renameCamera,
		saveAbout,
		uploadAboutPhoto,
		type AboutPhotoInfo,
		type CameraHealth
	} from '#lib/api.js';
	import { preparePhoto } from '#lib/photo.js';
	import { tick } from 'svelte';
	import { Button } from '#lib/components/ui/button/index.js';
	import * as Card from '#lib/components/ui/card/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import { Label } from '#lib/components/ui/label/index.js';
	import AboutContent from './AboutContent.svelte';
	import AdminLocationCard from './AdminLocationCard.svelte';

	let cameras = $state<CameraHealth[]>([]);
	let cameraId = $state<number | null>(null);
	let markdown = $state('');
	let saved = $state('');
	let photos = $state<AboutPhotoInfo[]>([]);
	let note = $state<{ text: string; error: boolean } | null>(null);
	let busy = $state(false);
	let textarea = $state<HTMLTextAreaElement>();
	let confirmingDelete = $state<number | null>(null);
	// The camera's name, as being edited.
	let name = $state('');
	const currentName = $derived(cameras.find((c) => c.id === cameraId)?.name ?? '');
	$effect(() => {
		name = currentName;
	});
	let nameNote = $state<{ text: string; error: boolean } | null>(null);

	async function saveName(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		nameNote = null;
		try {
			const result = await renameCamera(cameraId!, name);
			if (typeof result === 'string') {
				nameNote = { text: result, error: true };
			} else {
				cameras = cameras.map((c) => (c.id === cameraId ? { ...c, name: result.name } : c));
				nameNote = { text: 'Renamed. The new name shows everywhere, including alerts and emails.', error: false };
			}
		} catch (e) {
			const cancelled = e instanceof DOMException && e.name === 'NotAllowedError';
			nameNote = { text: cancelled ? 'Cancelled — changes need a passkey check.' : (e as Error).message, error: true };
		} finally {
			busy = false;
		}
	}

	// Until the chosen camera's text has loaded, editing would be overwritten.
	let loading = $state(true);
	const dirty = $derived(markdown !== saved);

	$effect(() => {
		getCameras().then((r) => {
			cameras = r.cameras;
			cameraId ??= r.cameras[0]?.id ?? null;
		});
	});

	$effect(() => {
		if (cameraId === null) return;
		const id = cameraId;
		loading = true;
		getAbout(id).then((a) => {
			if (cameraId !== id) return; // switched cameras meanwhile
			markdown = saved = a.markdown;
			photos = a.photos;
			loading = false;
		});
	});

	async function act(action: () => Promise<string | null>, success: string) {
		busy = true;
		note = null;
		try {
			const error = await action();
			note = error ? { text: error, error: true } : { text: success, error: false };
		} catch (e) {
			const cancelled = e instanceof DOMException && e.name === 'NotAllowedError';
			note = { text: cancelled ? 'Cancelled — changes need a passkey check.' : (e as Error).message, error: true };
		} finally {
			busy = false;
		}
	}

	function save() {
		const text = markdown;
		act(async () => {
			const error = await saveAbout(cameraId!, text);
			if (!error) saved = text;
			return error;
		}, 'Saved. Viewers see it under “About this camera”.');
	}

	async function upload(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const files = [...(input.files ?? [])];
		input.value = '';
		await act(async () => {
			for (const file of files) {
				const result = await uploadAboutPhoto(cameraId!, await preparePhoto(file));
				if (typeof result === 'string') return result;
				photos = [...photos, result];
			}
			return null;
		}, files.length === 1 ? 'Photo added. Use “Insert” to place it in the text.' : 'Photos added.');
	}

	async function insert(photo: AboutPhotoInfo) {
		const snippet = `![Describe the photo](photo:${photo.id})`;
		const at = textarea?.selectionStart ?? markdown.length;
		const before = markdown.slice(0, at);
		const after = markdown.slice(at);
		// On its own line, so it shows as a picture rather than inside a sentence.
		const pre = before && !before.endsWith('\n\n') ? (before.endsWith('\n') ? '\n' : '\n\n') : '';
		const post = after.startsWith('\n') ? '' : '\n\n';
		markdown = before + pre + snippet + post + after;
		// Once the text box shows it: select "Describe the photo", ready to type over.
		await tick();
		const start = before.length + pre.length + 2;
		textarea?.focus();
		textarea?.setSelectionRange(start, start + 'Describe the photo'.length);
	}

	function remove(photo: AboutPhotoInfo) {
		if (confirmingDelete !== photo.id) {
			confirmingDelete = photo.id;
			return;
		}
		confirmingDelete = null;
		act(async () => {
			const error = await deleteAboutPhoto(cameraId!, photo.id);
			if (!error) photos = photos.filter((p) => p.id !== photo.id);
			return error;
		}, 'Photo deleted. Remove it from the text too, if it’s there.');
	}
</script>

{#if cameraId !== null}
	<Card.Root>
		<Card.Header>
			<Card.Title>Name</Card.Title>
			<Card.Description>How the camera is called everywhere: visits, alerts and emails.</Card.Description>
		</Card.Header>
		<Card.Content>
			<form class="flex items-end gap-2" onsubmit={saveName}>
				<div class="flex flex-1 flex-col gap-1.5">
					<Label for="camera-name">Camera name</Label>
					<Input id="camera-name" maxlength={60} bind:value={name} />
				</div>
				<Button type="submit" variant="secondary" disabled={busy || !name.trim() || name.trim() === currentName}>
					Rename
				</Button>
			</form>
			{#if nameNote}
				<p class={['mt-2 text-sm', nameNote.error && 'text-destructive']} data-testid="rename-note">{nameNote.text}</p>
			{/if}
		</Card.Content>
	</Card.Root>
	{#key cameraId}
		<AdminLocationCard {cameraId} />
	{/key}
{/if}

<Card.Root>
	<Card.Header>
		<Card.Title>About this camera</Card.Title>
		<Card.Description>
			What viewers see when they tap “About this camera”. Write in Markdown: **bold**, *italics*, # headings, - lists,
			[links](https://…). Add photos below and place them with “Insert”.
		</Card.Description>
	</Card.Header>
	<Card.Content class="flex flex-col gap-4">
		{#if cameras.length > 0}
			<div class="flex flex-col gap-1.5">
				<Label for="about-camera">Camera</Label>
				<select id="about-camera" class="rounded-md border px-2 py-1.5" bind:value={cameraId} disabled={dirty}>
					{#each cameras as c (c.id)}<option value={c.id}>{c.name}</option>{/each}
				</select>
			</div>
		{/if}

		<div class="flex flex-col gap-1.5">
			<Label for="about-text">Text</Label>
			<textarea
				id="about-text"
				bind:this={textarea}
				bind:value={markdown}
				disabled={loading}
				rows="12"
				maxlength="20000"
				class="bg-background rounded-md border p-3 font-mono text-sm"
				placeholder={'## Our screech owl box\n\nBuilt in 2026 and mounted 12 feet up an oak…'}
			></textarea>
		</div>
		<div class="flex items-center gap-3">
			<Button disabled={busy || !dirty || cameraId === null} onclick={save}>Save text</Button>
			{#if dirty}<span class="text-muted-foreground text-sm">Unsaved changes</span>{/if}
		</div>

		<div class="flex flex-col gap-2">
			<span class="text-sm font-medium">Photos</span>
			<p class="text-muted-foreground text-xs">
				Photos are shrunk to 2000 pixels and re-saved before uploading, which removes hidden details such as where they
				were taken.
			</p>
			{#if photos.length}
				<ul class="grid grid-cols-2 gap-3 sm:grid-cols-3" data-testid="about-photos">
					{#each photos as p (p.id)}
						<li class="flex flex-col gap-1.5 rounded-lg border p-2">
							{#if p.url}<img src={p.url} alt={`Photo ${p.id}`} class="aspect-[4/3] w-full rounded object-cover" />{/if}
							<span class="text-muted-foreground font-mono text-xs">photo:{p.id}</span>
							<div class="flex gap-1">
								<Button size="sm" variant="secondary" disabled={busy} onclick={() => insert(p)}>Insert</Button>
								<Button size="sm" variant="outline" disabled={busy} onclick={() => remove(p)}>
									{confirmingDelete === p.id ? 'Really delete?' : 'Delete'}
								</Button>
							</div>
						</li>
					{/each}
				</ul>
			{/if}
			<label class="self-start">
				<span class="sr-only">Add photos</span>
				<input
					type="file"
					accept="image/jpeg,image/png,image/webp,image/heic"
					multiple
					disabled={busy || cameraId === null}
					onchange={upload}
					class="file:bg-secondary file:mr-3 file:rounded-md file:border-0 file:px-3 file:py-1.5 text-sm"
					aria-label="Add photos"
				/>
			</label>
		</div>

		{#if note}
			<p class={['text-sm', note.error && 'text-destructive']} data-testid="about-note">{note.text}</p>
		{/if}

		<div class="flex flex-col gap-2 border-t pt-4">
			<span class="text-sm font-medium">Preview</span>
			{#if markdown.trim()}
				<AboutContent {markdown} {photos} />
			{:else}
				<p class="text-muted-foreground text-sm">Nothing yet.</p>
			{/if}
		</div>
	</Card.Content>
</Card.Root>
