import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';

// "About this camera": an admin writes Markdown; everyone reads it in a
// pop-up. (Photo uploads need a bucket; the server tests cover them.)
const DB = '../data/e2e.db';
const sql = (statement: string) => execFileSync('sqlite3', ['-cmd', '.timeout 5000', DB, statement]);

test('an admin writes About text; viewers read it, rendered and sanitized', async ({ page }, testInfo) => {
	const slug = `e2e-about-${testInfo.project.name}`;
	const name = `About box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com&step_up=1`);
	await expect(page).toHaveURL('/');

	// No About text yet: no link.
	const status = page.getByTestId('camera-status').filter({ hasText: name });
	await expect(status).toBeVisible();
	await expect(status.getByRole('button', { name: 'About this camera' })).toHaveCount(0);

	await page.goto('/admin/camera');
	await page.getByLabel('Camera', { exact: true }).selectOption({ label: name });
	const text = page.getByLabel('Text');
	await expect(text).toBeEnabled(); // that camera's text has loaded
	await text.fill(
		'## Our box\n\nA **screech owl** lives here. [Audubon](https://www.audubon.org)\n\n' +
			'<img src=x onerror="window.__pwned=1"><script>window.__pwned=2</script>'
	);
	// The preview renders as you type.
	const preview = page.getByTestId('about-content');
	await expect(preview.getByRole('heading', { name: 'Our box' })).toBeVisible();
	await expect(page.getByText('Unsaved changes')).toBeVisible();
	await page.getByRole('button', { name: 'Save text' }).click();
	await expect(page.getByTestId('about-note')).toContainText('Saved.');

	// A viewer's view: the link appears; the pop-up shows the rendered text.
	await page.getByRole('link', { name: 'Visits' }).click();
	await status.getByRole('button', { name: 'About this camera' }).click();
	const dialog = page.getByTestId('about-dialog');
	await expect(dialog.getByRole('heading', { name: `About ${name}` })).toBeVisible();
	await expect(dialog.locator('strong')).toHaveText('screech owl');
	const link = dialog.getByRole('link', { name: 'Audubon' });
	await expect(link).toHaveAttribute('target', '_blank');
	await expect(link).toHaveAttribute('rel', 'noopener noreferrer');
	// Raw HTML can't run anything.
	await expect(dialog.locator('script, [onerror]')).toHaveCount(0);
	expect(await page.evaluate(() => (window as { __pwned?: number }).__pwned)).toBeUndefined();

	await page.keyboard.press('Escape');
	await expect(dialog).not.toBeVisible();
});

test('viewers can’t open the camera editor', async ({ page }, testInfo) => {
	const viewer = `about-viewer-${testInfo.project.name}@example.com`;
	sql(`INSERT OR IGNORE INTO app_user (email, role) VALUES ('${viewer}', 'viewer')`);
	await page.goto(`/api/auth/dev-login?email=${viewer}`);
	await expect(page).toHaveURL('/');
	await page.goto('/admin/camera');
	await expect(page.getByText('Admins only')).toBeVisible();
});

test('an admin renames a camera; the new name shows on the Visits page', async ({ page }, testInfo) => {
	const slug = `e2e-rename-${testInfo.project.name}`;
	const before = `Rename box ${testInfo.project.name}`;
	const after = `Owl House ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${before}')`);
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com&step_up=1`);
	await expect(page).toHaveURL('/');
	await page.goto('/admin/camera');
	await page.getByLabel('Camera', { exact: true }).selectOption({ label: before });
	const field = page.getByLabel('Camera name');
	await expect(field).toHaveValue(before);
	await field.fill(after);
	await page.getByRole('button', { name: 'Rename' }).click();
	await expect(page.getByTestId('rename-note')).toContainText('Renamed.');
	await expect(page.getByLabel('Camera', { exact: true }).locator('option:checked')).toHaveText(after);

	await page.getByRole('link', { name: 'Visits' }).click();
	await expect(page.getByTestId('camera-status').filter({ hasText: after })).toBeVisible();
	await expect(page.getByTestId('camera-status').filter({ hasText: before })).toHaveCount(0);
});
