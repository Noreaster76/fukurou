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
	await page.getByRole('link', { name: 'Profile' }).click();
	await expect(page).toHaveURL('/profile');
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

test('an invited user can sign in with an emailed code', async ({ page, request }, testInfo) => {
	const user = `e2e-code-${testInfo.project.name}@example.com`;
	await page.goto('/');
	await page.getByLabel('No Google account? Get a code by email').fill(user);
	await page.getByRole('button', { name: 'Email me a code' }).click();
	await expect(page.getByTestId('code-sent')).toContainText(user);

	// The test server's log email backend keeps sent messages (dev only).
	const mail = await (await request.get(`/api/dev/outbox?to=${user}`)).json();
	expect(mail.to).toBe(user);
	const code = mail.subject.split(' ')[0];

	await page.getByLabel('Code').fill('000000' === code ? '111111' : '000000');
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('code-message')).toContainText('didn’t work');

	await page.getByLabel('Code').fill(code);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await page.getByRole('link', { name: 'Profile' }).click();
	await expect(page.getByTestId('signed-in-as')).toHaveText(`Signed in as ${user} (admin)`);
});

test('admins see the email-sending panel and can send a test email', async ({ page, request }) => {
	await page.goto(`/api/auth/dev-login?email=${ADMIN}`);
	await page.getByRole('link', { name: 'Admin' }).click();
	await page.getByRole('link', { name: 'Email' }).click();
	await expect(page).toHaveURL('/admin/email');
	await expect(page.getByTestId('email-status')).toContainText('Development mode');
	await page.getByRole('button', { name: 'Send test email' }).click();
	await expect(page.getByTestId('email-note')).toHaveText('Test email sent — check your inbox.');
	const mail = await (await request.get(`/api/dev/outbox?to=${ADMIN}`)).json();
	expect(mail.subject).toContain('test email');
});

test('the privacy page is public', async ({ page }) => {
	await page.goto('/');
	await page.getByRole('link', { name: 'Privacy' }).click();
	await expect(page).toHaveURL('/privacy');
	await expect(page.getByRole('heading', { name: 'Privacy', level: 1 })).toBeVisible();
	await expect(page.getByText('send-only permission')).toBeVisible();
	await expect(page.getByText('encrypted so that it can’t read them')).toBeVisible();
});

test('the favicon is the owl emoji', async ({ page, request }) => {
	// In the static HTML (not added by JavaScript), so it shows immediately.
	const html = await (await request.get('/')).text();
	expect(html).toContain('<link rel="icon" href="/favicon.svg" type="image/svg+xml"');
	const res = await request.get('/favicon.svg');
	expect(res.headers()['content-type']).toContain('image/svg+xml');
	expect(await res.text()).toContain('🦉');
	await page.goto('/');
	await expect(page.locator('link[rel="icon"]')).toHaveAttribute('href', '/favicon.svg');
});

test('the Alerts card says notifications are not text messages', async ({ page }) => {
	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	await page.goto('/profile');
	await expect(page.getByTestId('not-sms')).toContainText('not text messages (SMS)');
	await expect(page.getByTestId('not-sms')).toContainText('never needs your phone number');
});

test('people can change their display name on the Profile page', async ({ page }, testInfo) => {
	const user = `e2e-code-${testInfo.project.name}@example.com`;
	await page.goto(`/api/auth/dev-login?email=${user}`);
	await page.goto('/profile');
	await page.getByLabel('Display name').fill('Owl Watcher');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByTestId('profile-note')).toHaveText('Saved.');
	await page.reload();
	await expect(page.getByLabel('Display name')).toHaveValue('Owl Watcher');
});

test('/admin opens the Users tab', async ({ page }) => {
	await page.goto(`/api/auth/dev-login?email=${ADMIN}`);
	await page.goto('/admin');
	await expect(page).toHaveURL('/admin/users');
	await expect(page.getByRole('navigation', { name: 'Admin' })).toBeVisible();
});
