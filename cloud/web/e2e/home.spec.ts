import { expect, test } from '@playwright/test';

// The test server runs with DEV_LOGIN=1 (a sign-in shortcut that exists only
// outside production) and a pre-created admin, e2e-admin@example.com — see
// playwright.config.ts.
const ADMIN = 'e2e-admin@example.com';

test('signed out: shows the invitation-only sign-in card', async ({ page }) => {
	await page.goto('/');
	await expect(page).toHaveTitle('fukurō');
	const google = page.getByRole('link', { name: 'Sign in with Google' });
	await expect(google).toBeVisible();
	await expect(google).toHaveAttribute('href', '/api/auth/google/start');
});

test('an invited user can sign in and out', async ({ page }) => {
	await page.goto(`/api/auth/dev-login?email=${ADMIN}`);
	await expect(page).toHaveURL('/');
	await expect(page.getByTestId('signed-in-as')).toHaveText(`Signed in as ${ADMIN} (admin)`);

	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
	// Really signed out, not just hidden: reloading keeps it that way.
	await page.reload();
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
});

test('an uninvited account sees "not invited"', async ({ page }) => {
	await page.goto('/api/auth/dev-login?email=stranger@example.com');
	await expect(page).toHaveURL('/not-invited');
	await expect(page.getByText('This account isn’t invited')).toBeVisible();
});

test('a cancelled Google sign-in explains itself', async ({ page }) => {
	await page.goto('/?signin=cancelled');
	await expect(page.getByTestId('signin-message')).toHaveText('Sign-in was cancelled.');
});

test('deep links load the app, whose router handles the path', async ({ page }) => {
	// The server answers any non-API path with the app; the app's client-side
	// router then decides. This path doesn't exist, so the app shows its 404.
	const res = await page.goto('/some/deep/link');
	expect(res?.status()).toBe(200);
	await expect(page.getByRole('heading', { name: '404' })).toBeVisible();
});

test('pages are served with a strict content security policy', async ({ page }) => {
	const res = await page.goto('/');
	expect(res?.headers()['content-security-policy']).toContain("frame-ancestors 'none'");
	// The page's own CSP (from SvelteKit) allows only same-origin scripts plus
	// its hashed bootstrap script — no inline scripts from anywhere else.
	const meta = await page
		.locator('meta[http-equiv="content-security-policy"]')
		.getAttribute('content');
	expect(meta).toMatch(/script-src 'self' 'sha256-[^;]*;/);
	expect(meta?.match(/script-src[^;]*/)?.[0]).not.toContain('unsafe-inline');
});
