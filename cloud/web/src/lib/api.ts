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
