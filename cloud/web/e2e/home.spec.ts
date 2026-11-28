import { expect, test } from '@playwright/test';

test('home page loads and reports the server healthy', async ({ page }) => {
	await page.goto('/');
	await expect(page).toHaveTitle('fukurō');
	await expect(page.getByTestId('server-status')).toHaveText('Server and database are up.');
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
	expect(meta).toContain("script-src 'self' 'sha256-");
	expect(meta).not.toContain('unsafe-inline\'; script'); // scripts never allow unsafe-inline
});
