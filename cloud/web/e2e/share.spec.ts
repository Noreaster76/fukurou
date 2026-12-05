import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';

// Share links. (The test server has no bucket, so the public page's
// successful view is shown from a stubbed answer; server tests cover the
// real one.)
const DB = '../data/e2e.db';
// Sample visits count as "an animal was detected" (the Visits page shows only
// those unless asked); tests of motion-only visits clear it explicitly.
const sql = (statement: string) =>
	execFileSync('sqlite3', [
		'-cmd',
		'.timeout 5000',
		DB,
		statement.includes('INTO visit')
			? `${statement}; UPDATE visit SET detected_at = started_at WHERE detected_at IS NULL AND visit_key NOT LIKE 'motion-%'`
			: statement
	]);

test('share a still: create a link, see it on Profile and Admin, turn it off', async ({ page, browser }, testInfo) => {
	const slug = `e2e-share-${testInfo.project.name}`;
	const name = `Share box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'v-${slug}', '2096-06-01T12:00:00.000Z' FROM camera WHERE slug = '${slug}'`);
	sql(`INSERT OR IGNORE INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
	     SELECT v.id, 'still', 'e2e/${slug}.jpg', 'image/jpeg', 1000, '2096-06-01T12:00:02.000Z'
	     FROM visit v WHERE v.visit_key = 'v-${slug}'`);
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com`);

	const visit = page.getByTestId('visit').filter({ hasText: name });
	await visit.getByRole('button', { name: /Share/ }).click();
	const dialog = page.getByTestId('share-dialog');
	await expect(dialog.getByRole('heading', { name: 'Share this still' })).toBeVisible();
	await expect(dialog).toContainText('for 7 days');
	await expect(dialog.getByTestId('preview-note')).toContainText('preview picture');
	await dialog.getByRole('button', { name: 'Create link' }).click();
	const link = dialog.getByLabel('Share link');
	await expect(link).toHaveValue(/\/s\/[A-Za-z0-9]{22}$/);
	const url = await link.inputValue();
	await dialog.getByRole('button', { name: 'Done' }).click();
	await expect(dialog).not.toBeVisible();

	// Someone else opens it, signed out.
	const stranger = await (await browser.newContext()).newPage();
	await stranger.route('**/api/share/*', (route) =>
		route.fulfill({
			json: {
				title: `A moment at ${name}`,
				kind: 'still',
				content_type: 'image/jpeg',
				captured_at: '2096-06-01T12:00:02.000Z',
				timezone: 'America/New_York',
				camera: name,
				expires_at: '2096-06-02T12:00:00.000Z',
				url: '/favicon.svg',
				download_url: '/favicon.svg?download',
				filename: 'fukuro-share-box.jpg'
			}
		})
	);
	await stranger.goto(new URL(url).pathname);
	await expect(stranger.getByTestId('share-title')).toHaveText(`A moment at ${name}`);
	await expect(stranger.getByRole('link', { name: 'Download' })).toHaveAttribute('href', '/favicon.svg?download');
	await expect(stranger.locator('meta[name="robots"]')).toHaveAttribute('content', 'noindex');
	await expect(stranger.getByRole('navigation', { name: 'Main' })).toHaveCount(0);

	// The real answer for an unknown link: expired.
	const gone = await (await browser.newContext()).newPage();
	await gone.goto('/s/AAAAAAAAAAAAAAAAAAAAAA');
	await expect(gone.getByTestId('share-gone')).toHaveText('This link has expired or been turned off.');

	// Admin → Sharing lists it, with who made it.
	await page.goto('/admin/sharing');
	await expect(page.getByTestId('share-row').filter({ hasText: name })).toContainText('by e2e-users');

	// Profile: listed, and can be turned off (two clicks).
	await page.goto('/profile');
	const row = page.getByTestId('share-row').filter({ hasText: name });
	await expect(row).toContainText('Works until');
	await row.getByRole('button', { name: 'Turn off' }).click();
	await row.getByRole('button', { name: 'Really turn off?' }).click();
	await expect(page.getByTestId('shares-note')).toHaveText('Link turned off.');
	await expect(row).toContainText('Turned off');
});
