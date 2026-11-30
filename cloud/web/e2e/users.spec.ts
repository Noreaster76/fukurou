import { expect, test, type Page } from '@playwright/test';

// Admin user management, end to end. Each browser project has its own admin
// (see playwright.config.ts) and invites its own viewer, so parallel runs
// don't collide. `step_up=1` (dev-only) stands in for the passkey check,
// which passkeys.spec.ts exercises for real.

async function signInAs(page: Page, email: string, stepUp = false) {
	await page.goto(`/api/auth/dev-login?email=${email}${stepUp ? '&step_up=1' : ''}`);
	await expect(page).toHaveURL('/');
	await page.goto('/profile');
	await expect(page.getByTestId('signed-in-as')).toContainText(email);
}

async function signOut(page: Page) {
	await page.goto('/profile');
	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
}

const row = (page: Page, email: string) => page.locator(`[data-testid="user-row"][data-email="${email}"]`);

test('an admin invites a viewer, who signs in without admin powers; then access is removed and restored', async ({
	page,
	request
}, testInfo) => {
	const admin = `e2e-users-${testInfo.project.name}@example.com`;
	const viewer = `viewer-${testInfo.project.name}@example.com`;

	await signInAs(page, admin, true);
	await page.getByRole('link', { name: 'Admin', exact: true }).click();
	await expect(page).toHaveURL('/admin/users');
	await expect(row(page, admin)).toContainText('(you)');

	// Invite, with an email.
	await page.getByLabel('Email address').fill(viewer);
	await page.getByRole('button', { name: 'Invite' }).click();
	await expect(page.getByTestId('users-note')).toHaveText(`Invited ${viewer} — invitation emailed.`);
	await expect(row(page, viewer).getByTestId('user-status')).toContainText('hasn’t signed in yet');
	const mail = await (await request.get(`/api/dev/outbox?to=${viewer}`)).json();
	expect(mail.subject).toContain('invited you to fukurō');

	// The viewer can sign in but has no admin features.
	await signOut(page);
	await signInAs(page, viewer);
	await expect(page.getByTestId('signed-in-as')).not.toContainText('(admin)');
	// The nav offers Visits and Profile, but no Admin.
	await expect(page.getByRole('link', { name: 'Visits' })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Admin', exact: true })).toHaveCount(0);
	await expect(page.getByTestId('step-up-status')).toHaveCount(0);
	await page.goto('/admin/users');
	await expect(page.getByText('Admins only')).toBeVisible();

	// Back as the admin: the viewer now shows as active; deactivate (two clicks).
	await signOut(page);
	await signInAs(page, admin, true);
	await page.goto('/admin/users');
	await expect(row(page, viewer).getByTestId('user-status')).toContainText('Active');
	await row(page, viewer).getByRole('button', { name: 'Deactivate' }).click();
	await row(page, viewer).getByRole('button', { name: 'Really remove access?' }).click();
	await expect(page.getByTestId('users-note')).toHaveText(`${viewer} no longer has access.`);
	await expect(row(page, viewer).getByTestId('user-status')).toContainText('Deactivated');

	// The viewer can no longer sign in…
	const refused = await request.get(`/api/auth/dev-login?email=${viewer}`, { maxRedirects: 0 });
	expect(refused.headers()['location']).toBe('/not-invited');

	// …until reactivated.
	await row(page, viewer).getByRole('button', { name: 'Reactivate' }).click();
	await expect(page.getByTestId('users-note')).toHaveText(`${viewer} has access again.`);
	await expect(row(page, viewer).getByRole('button', { name: 'Make admin' })).toBeVisible();
});

test('you can’t deactivate yourself (no button), and duplicates are refused', async ({ page }, testInfo) => {
	const admin = `e2e-users-${testInfo.project.name}@example.com`;
	await signInAs(page, admin, true);
	await page.goto('/admin/users');
	await expect(row(page, admin).getByRole('button', { name: 'Deactivate' })).toHaveCount(0);
	await page.getByLabel('Email address').fill(admin);
	await page.getByRole('button', { name: 'Invite' }).click();
	await expect(page.getByTestId('users-note')).toHaveText('That person is already invited.');
});
