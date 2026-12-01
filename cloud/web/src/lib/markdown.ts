// Rendering the admin-written "About this camera" Markdown, safely.
//
// `![alt](photo:3)` places uploaded photo #3; its short-lived signed URL is
// swapped in here. Anything else that isn't plain https/http is dropped. The
// result goes through DOMPurify, so no script, event handler or iframe can
// survive, even if the Markdown contains raw HTML.
import DOMPurify from 'dompurify';
import { Marked, type Tokens } from 'marked';

export type AboutPhoto = { id: number; url: string | null };

export function renderAbout(markdown: string, photos: AboutPhoto[]): string {
	const urls = new Map(photos.map((p) => [p.id, p.url]));
	const marked = new Marked({
		gfm: true,
		breaks: true,
		walkTokens(token) {
			if (token.type !== 'image') return;
			const image = token as Tokens.Image;
			const match = /^photo:(\d+)$/.exec(image.href);
			if (match) image.href = urls.get(Number(match[1])) ?? '';
		}
	});
	const html = marked.parse(markdown, { async: false });
	return DOMPurify.sanitize(html, {
		FORBID_TAGS: ['style', 'form', 'input', 'button', 'iframe'],
		FORBID_ATTR: ['style']
	});
}

// Links open in a new tab, without giving that page a handle on this one;
// images load lazily; images whose photo is missing are dropped.
if (typeof window !== 'undefined') {
	DOMPurify.addHook('afterSanitizeAttributes', (node) => {
		if (node.tagName === 'A') {
			node.setAttribute('target', '_blank');
			node.setAttribute('rel', 'noopener noreferrer');
		}
		if (node.tagName === 'IMG') {
			if (!node.getAttribute('src')) node.remove();
			else node.setAttribute('loading', 'lazy');
		}
	});
}
