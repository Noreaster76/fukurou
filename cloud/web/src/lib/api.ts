import { createPasskey, usePasskey } from './webauthn.js';

// Small typed wrapper around the Rust server's JSON API. Requests are
// same-origin, so the session cookie rides along automatically and the
// browser adds the Origin header the server's cross-site guard checks.

export type Me = {
	id: number;
	email: string;
	name: string | null;
	role: 'admin' | 'viewer';
};

/** The signed-in user, or `null` if nobody is signed in. */
export async function getMe(): Promise<Me | null> {
	const res = await fetch('/api/me');
	if (res.status === 401) return null;
	if (!res.ok) throw new Error(`GET /api/me failed: ${res.status}`);
	return res.json();
}

export async function signOut(): Promise<void> {
	const res = await fetch('/api/auth/logout', { method: 'POST' });
	if (!res.ok) throw new Error(`sign-out failed: ${res.status}`);
}

/** Where the "Sign in with Google" button sends the browser. */
export const googleSignInUrl = '/api/auth/google/start';

async function postJson<T>(url: string, body: unknown): Promise<{ ok: boolean; status: number; data: T }> {
	const res = await fetch(url, {
		method: 'POST',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(body)
	});
	return { ok: res.ok, status: res.status, data: await res.json().catch(() => ({}) as T) };
}

/** Ask for a sign-in code. The answer is the same whether or not the address
 * is invited; `rateLimited` means "slow down". */
export async function requestEmailCode(email: string): Promise<{ rateLimited: boolean }> {
	const res = await postJson('/api/auth/email/start', { email });
	if (res.status === 429) return { rateLimited: true };
	if (!res.ok) throw new Error(`requesting a code failed: ${res.status}`);
	return { rateLimited: false };
}

/** Trade a code for a session. Returns the user, or an error message. */
export async function verifyEmailCode(email: string, code: string): Promise<Me | string> {
	const res = await postJson<Me & { error?: string }>('/api/auth/email/verify', { email, code });
	if (res.ok) return res.data;
	return res.data.error ?? 'That code didn’t work.';
}

export type EmailStatus = { backend: 'gmail' | 'log'; sender: string | null };

export async function getEmailStatus(): Promise<EmailStatus> {
	const res = await fetch('/api/admin/email');
	if (!res.ok) throw new Error(`GET /api/admin/email failed: ${res.status}`);
	return res.json();
}

/** Send a test email to the signed-in admin; returns an error message on failure. */
export async function sendTestEmail(): Promise<string | null> {
	const res = await postJson<{ error?: string }>('/api/admin/email/test', {});
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

export const connectGmailUrl = '/api/admin/gmail/connect';

/** Stop sending from the connected Gmail account (and revoke the grant). */
export async function disconnectGmail(): Promise<string | null> {
	const res = await postJson<{ error?: string }>('/api/admin/gmail/disconnect', {});
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

// --- Passkeys and step-up ----------------------------------------------------

export type PasskeyInfo = { id: number; name: string; created_at: string; last_used_at: string | null };
export type PasskeyStatus = { passkeys: PasskeyInfo[]; step_up_until: number | null };

export async function getPasskeys(): Promise<PasskeyStatus> {
	const res = await fetch('/api/admin/passkeys');
	if (!res.ok) throw new Error(`GET /api/admin/passkeys failed: ${res.status}`);
	return res.json();
}

async function postOrThrow<T>(url: string, body: unknown): Promise<T> {
	const res = await postJson<T & { error?: string }>(url, body);
	if (!res.ok) throw new Error(res.data.error ?? `${url} failed (${res.status})`);
	return res.data;
}

/** Enroll a passkey on this device (the browser shows its own prompt). */
export async function enrollPasskey(name: string): Promise<void> {
	const options = await postOrThrow<{ publicKey: Record<string, unknown> }>('/api/admin/passkeys/register/start', {});
	const credential = await createPasskey(options);
	await postOrThrow('/api/admin/passkeys/register/finish', { credential, name });
}

/** Check one of my passkeys, unlocking admin actions for 12 hours. */
export async function verifyPasskey(): Promise<void> {
	const options = await postOrThrow<{ publicKey: Record<string, unknown> }>('/api/admin/step-up/start', {});
	const credential = await usePasskey(options);
	await postOrThrow('/api/admin/step-up/finish', { credential });
}

/** Make sure admin actions are unlocked: verify (or, with no passkey yet,
 * enroll) as needed. Throws if the person cancels. */
export async function ensureStepUp(defaultName = 'This device'): Promise<void> {
	const status = await getPasskeys();
	if (status.step_up_until && status.step_up_until * 1000 > Date.now()) return;
	if (status.passkeys.length === 0) await enrollPasskey(defaultName);
	else await verifyPasskey();
}

export async function deletePasskey(id: number): Promise<string | null> {
	const res = await fetch(`/api/admin/passkeys/${id}`, { method: 'DELETE' });
	if (res.ok) return null;
	const data = await res.json().catch(() => ({}));
	return data.error ?? `failed (${res.status})`;
}

// --- Admin: users --------------------------------------------------------------

export type AdminUser = {
	id: number;
	email: string;
	name: string | null;
	role: 'admin' | 'viewer';
	created_at: string;
	first_signed_in_at: string | null;
	last_active_at: string | null;
	deactivated_at: string | null;
	invited_by: string | null;
};

export async function listUsers(): Promise<AdminUser[]> {
	const res = await fetch('/api/admin/users');
	if (!res.ok) throw new Error(`GET /api/admin/users failed: ${res.status}`);
	return (await res.json()).users;
}

/** Run an admin change, doing the passkey step-up first if needed. Returns an
 * error message, or null on success. */
async function adminChange(url: string, body: unknown): Promise<string | null> {
	await ensureStepUp();
	const res = await postJson<{ error?: string }>(url, body);
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

export async function inviteUser(
	email: string,
	role: 'admin' | 'viewer',
	sendEmail: boolean
): Promise<{ error: string | null; emailed: boolean }> {
	await ensureStepUp();
	const res = await postJson<{ error?: string; emailed?: boolean }>('/api/admin/users', {
		email,
		role,
		send_email: sendEmail
	});
	return res.ok
		? { error: null, emailed: !!res.data.emailed }
		: { error: res.data.error ?? `failed (${res.status})`, emailed: false };
}

export const setUserRole = (id: number, role: 'admin' | 'viewer') =>
	adminChange(`/api/admin/users/${id}/role`, { role });
export const deactivateUser = (id: number) => adminChange(`/api/admin/users/${id}/deactivate`, {});
export const reactivateUser = (id: number) => adminChange(`/api/admin/users/${id}/reactivate`, {});

// --- Visits --------------------------------------------------------------------

export type VisitMedia = {
	id: number;
	kind: 'arrival_clip' | 'departure_clip' | 'still';
	content_type: string;
	bytes: number;
	captured_at: string;
	url: string | null;
	pinned: boolean;
};

export type Visit = {
	id: number;
	camera: string;
	started_at: string;
	ended_at: string | null;
	label: string | null;
	/** Frigate detected an animal. */
	detected: boolean;
	/** Strong motion after dark: likely an animal the detector missed. */
	night_motion: boolean;
	media: VisitMedia[];
};

/** Visits newest first; `before`/`after` bound them (ISO times);
 * `animalsOnly` leaves out motion-only visits. */
export async function listVisits(
	range: { before?: string; after?: string; animalsOnly?: boolean } = {}
): Promise<{ visits: Visit[]; next_before: string | null }> {
	const params = new URLSearchParams();
	if (range.before) params.set('before', range.before);
	if (range.after) params.set('after', range.after);
	if (range.animalsOnly) params.set('detected', '1');
	const res = await fetch(`/api/visits${params.size ? `?${params}` : ''}`);
	if (!res.ok) throw new Error(`GET /api/visits failed: ${res.status}`);
	return res.json();
}

/** Start times of the visits in [from, to), for the calendar. */
export async function visitTimes(from: Date, to: Date, animalsOnly = false): Promise<Date[]> {
	const params = new URLSearchParams({ from: from.toISOString(), to: to.toISOString() });
	if (animalsOnly) params.set('detected', '1');
	const res = await fetch(`/api/visits/times?${params}`);
	if (!res.ok) throw new Error(`GET /api/visits/times failed: ${res.status}`);
	const body: { times: string[] } = await res.json();
	return body.times.map((t) => new Date(t));
}

// --- Pinning and storage ---------------------------------------------------------

export async function setPinned(mediaId: number, pinned: boolean): Promise<void> {
	const res = await postJson(`/api/media/${mediaId}/${pinned ? 'pin' : 'unpin'}`, {});
	if (!res.ok) throw new Error(`${pinned ? 'pinning' : 'unpinning'} failed (${res.status})`);
}

export type StorageUsage = { used_bytes: number; pinned_bytes: number; budget_bytes: number };

export async function getStorage(): Promise<StorageUsage> {
	const res = await fetch('/api/admin/storage');
	if (!res.ok) throw new Error(`GET /api/admin/storage failed: ${res.status}`);
	return res.json();
}

/** Change the storage budget (passkey check first if needed). */
export async function setStorageBudget(budgetGb: number): Promise<StorageUsage | string> {
	await ensureStepUp();
	const res = await postJson<StorageUsage & { error?: string }>('/api/admin/storage', { budget_gb: budgetGb });
	return res.ok ? res.data : (res.data.error ?? `failed (${res.status})`);
}

// --- Alerts ---------------------------------------------------------------------

export type AlertCamera = { camera_id: number; name: string; email: boolean; push: boolean };
export type AlertSettings = { cameras: AlertCamera[]; push_public_key: string; push_subscriptions: number };

export async function getAlerts(): Promise<AlertSettings> {
	const res = await fetch('/api/alerts');
	if (!res.ok) throw new Error(`GET /api/alerts failed: ${res.status}`);
	return res.json();
}

export async function setAlerts(cameraId: number, email: boolean, push: boolean): Promise<void> {
	const res = await postJson('/api/alerts', { camera_id: cameraId, email, push });
	if (!res.ok) throw new Error(`saving alert settings failed (${res.status})`);
}

/** Subscribe this browser to push (asks for notification permission). */
export async function subscribeThisDevice(publicKey: string): Promise<void> {
	const permission = await Notification.requestPermission();
	if (permission !== 'granted') throw new Error('Notifications are blocked for this site in this browser.');
	const registration = await navigator.serviceWorker.ready;
	const key = Uint8Array.from(atob(publicKey.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
	const subscription = await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
	const res = await postJson('/api/push/subscribe', subscription.toJSON());
	if (!res.ok) throw new Error(`registering this device failed (${res.status})`);
}

export async function unsubscribeThisDevice(): Promise<void> {
	const registration = await navigator.serviceWorker.ready;
	const subscription = await registration.pushManager.getSubscription();
	if (!subscription) return;
	await postJson('/api/push/unsubscribe', { endpoint: subscription.endpoint });
	await subscription.unsubscribe();
}

export async function sendTestPush(): Promise<void> {
	const res = await postJson('/api/push/test', {});
	if (!res.ok) throw new Error(`sending a test failed (${res.status})`);
}

/** Change my display name (blank clears it); returns an error message or null. */
export async function updateName(name: string): Promise<string | null> {
	const res = await postJson<{ error?: string }>('/api/me', { name });
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

// --- Camera health -----------------------------------------------------------------

export type CameraHealth = {
	id: number;
	name: string;
	checked_in_at: string | null;
	streaming_at: string | null;
	has_about: boolean;
};

export async function getCameras(): Promise<{ cameras: CameraHealth[]; now: string }> {
	const res = await fetch('/api/cameras');
	if (!res.ok) throw new Error(`GET /api/cameras failed: ${res.status}`);
	return res.json();
}

// --- About this camera ----------------------------------------------------------

export type AboutPhotoInfo = { id: number; url: string | null; bytes: number };
export type About = {
	camera_id: number;
	name: string;
	markdown: string;
	updated_at: string | null;
	photos: AboutPhotoInfo[];
};

export async function getAbout(cameraId: number): Promise<About> {
	const res = await fetch(`/api/cameras/${cameraId}/about`);
	if (!res.ok) throw new Error(`loading the camera's About text failed (${res.status})`);
	return res.json();
}

/** Save the About text; returns an error message or null. */
export async function saveAbout(cameraId: number, markdown: string): Promise<string | null> {
	await ensureStepUp();
	const res = await postJson<{ error?: string }>(`/api/admin/cameras/${cameraId}/about`, { markdown });
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

/** Upload one photo (already shrunk and re-encoded); returns it or an error message. */
export async function uploadAboutPhoto(cameraId: number, photo: Blob): Promise<AboutPhotoInfo | string> {
	await ensureStepUp();
	const res = await fetch(`/api/admin/cameras/${cameraId}/photos`, {
		method: 'POST',
		headers: { 'Content-Type': photo.type || 'image/jpeg' },
		body: photo
	});
	const data = await res.json().catch(() => ({}));
	return res.ok ? data : (data.error ?? `upload failed (${res.status})`);
}

export async function deleteAboutPhoto(cameraId: number, photoId: number): Promise<string | null> {
	await ensureStepUp();
	const res = await postJson<{ error?: string }>(`/api/admin/cameras/${cameraId}/photos/${photoId}/delete`, {});
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

/** Rename a camera; returns the new name or an error message. */
export async function renameCamera(cameraId: number, name: string): Promise<{ name: string } | string> {
	await ensureStepUp();
	const res = await postJson<{ name?: string; error?: string }>(`/api/admin/cameras/${cameraId}/name`, { name });
	return res.ok && res.data.name ? { name: res.data.name } : (res.data.error ?? `failed (${res.status})`);
}

// --- Camera time and weather ----------------------------------------------------

export type Conditions = {
	timezone: string;
	weather: { temperature_c: number; weather_code: number; is_day: boolean } | null;
};

export async function getConditions(cameraId: number): Promise<Conditions> {
	const res = await fetch(`/api/cameras/${cameraId}/conditions`);
	if (!res.ok) throw new Error(`loading the camera's weather failed (${res.status})`);
	return res.json();
}

export type CameraLocation = { latitude: number | null; longitude: number | null; timezone: string };

export async function getLocation(cameraId: number): Promise<CameraLocation> {
	const res = await fetch(`/api/admin/cameras/${cameraId}/location`);
	if (!res.ok) throw new Error(`loading the camera's location failed (${res.status})`);
	return res.json();
}

/** Save (or, with nulls, clear) a camera's location; returns it or an error message. */
export async function setLocation(
	cameraId: number,
	latitude: number | null,
	longitude: number | null
): Promise<CameraLocation | string> {
	await ensureStepUp();
	const res = await postJson<CameraLocation & { error?: string }>(`/api/admin/cameras/${cameraId}/location`, {
		latitude,
		longitude
	});
	return res.ok ? res.data : (res.data.error ?? `failed (${res.status})`);
}

// --- Live view -----------------------------------------------------------------------

/** Ask for (or keep) the live stream; "live" once chunks are flowing. */
export async function watchLive(cameraId: number): Promise<{ status: 'starting' | 'live'; playlist: string }> {
	const res = await postJson<{ status: 'starting' | 'live'; playlist: string }>(`/api/cameras/${cameraId}/live/watch`, {});
	if (!res.ok) throw new Error(`starting live view failed (${res.status})`);
	return res.data;
}

// --- Share links ---------------------------------------------------------------------

export type ShareLink = {
	id: number;
	media_id: number;
	kind: 'arrival_clip' | 'departure_clip' | 'still';
	captured_at: string;
	camera: string;
	created_at: string;
	expires_at: string;
	revoked_at: string | null;
	active: boolean;
	created_by: string;
};

/** Make a 7-day share link; returns it or an error message. */
export async function createShare(mediaId: number): Promise<{ id: number; url: string; expires_at: string } | string> {
	const res = await postJson<{ id: number; url: string; expires_at: string; error?: string }>(`/api/media/${mediaId}/share`, {});
	return res.ok ? res.data : (res.data.error ?? `failed (${res.status})`);
}

export async function listShares(all = false): Promise<ShareLink[]> {
	const res = await fetch(all ? '/api/admin/shares' : '/api/shares');
	if (!res.ok) throw new Error(`loading share links failed (${res.status})`);
	return (await res.json()).links;
}

export async function revokeShare(id: number): Promise<string | null> {
	const res = await postJson<{ error?: string }>(`/api/shares/${id}/revoke`, {});
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}

export type SharedItem = {
	title: string;
	kind: ShareLink['kind'];
	content_type: string;
	captured_at: string;
	timezone: string;
	camera: string;
	expires_at: string;
	url: string;
	download_url: string;
	filename: string;
};

/** What a share link shows; null if it has expired or been turned off. */
export async function openShare(token: string): Promise<SharedItem | null> {
	const res = await fetch(`/api/share/${encodeURIComponent(token)}`);
	if (res.status === 404) return null;
	if (!res.ok) throw new Error(`loading the shared item failed (${res.status})`);
	return res.json();
}

/** Admins: delete a visit and its clips, stills and share links; returns an error message or null. */
export async function deleteVisit(visitId: number): Promise<string | null> {
	await ensureStepUp();
	const res = await postJson<{ error?: string }>(`/api/admin/visits/${visitId}/delete`, {});
	return res.ok ? null : (res.data.error ?? `failed (${res.status})`);
}
