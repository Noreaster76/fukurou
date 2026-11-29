/// <reference lib="webworker" />
// fukurō's service worker: receives push notifications and opens the visit
// when one is tapped. (No offline caching — the app needs the network anyway.)
declare const self: ServiceWorkerGlobalScope;

self.addEventListener('push', (event) => {
	let data: { title?: string; body?: string; url?: string } = {};
	try {
		data = event.data?.json() ?? {};
	} catch {
		data = { body: event.data?.text() };
	}
	event.waitUntil(
		self.registration.showNotification(data.title ?? 'fukurō', {
			body: data.body ?? '',
			icon: '/icons/owl-192.png',
			badge: '/icons/owl-192.png',
			data: { url: data.url ?? '/' }
		})
	);
});

self.addEventListener('notificationclick', (event) => {
	event.notification.close();
	const url: string = event.notification.data?.url ?? '/';
	event.waitUntil(
		(async () => {
			// Reuse an open fukurō window if there is one.
			const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
			for (const w of windows) {
				if (new URL(w.url).origin === self.location.origin) {
					await w.focus();
					return w.navigate(url);
				}
			}
			return self.clients.openWindow(url);
		})()
	);
});
