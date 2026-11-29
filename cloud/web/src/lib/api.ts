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
