import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';

// The e2e server has no bucket, so visits are added straight to its SQLite
// database (the device API's own tests cover uploads). Each browser project
// uses its own camera so parallel runs don't collide.
const DB = '../data/e2e.db';
// .timeout: wait (up to 5 s) if the server or the other project is writing,
// instead of failing at once with "database is locked".
const sql = (statement: string) => execFileSync('sqlite3', ['-cmd', '.timeout 5000', DB, statement]);

test('signed-in people see visits, newest first', async ({ page }, testInfo) => {
	const slug = `e2e-${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', 'Test box ${testInfo.project.name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at, ended_at, label)
	     SELECT id, 'v-${slug}', '2099-01-01T12:00:00.000Z', '2099-01-01T12:30:00.000Z', 'bird' FROM camera WHERE slug = '${slug}'`);

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: `Test box ${testInfo.project.name}` });
	await expect(visit).toBeVisible();
	await expect(visit).toContainText('30 minutes · bird');
	await expect(visit).toContainText('No clips or stills (older ones are removed to save space unless pinned).');
});

test('anyone signed in can pin a still, and it stays pinned', async ({ page }, testInfo) => {
	const slug = `e2e-pin-${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', 'Pin box ${testInfo.project.name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'v-${slug}', '2098-06-01T12:00:00.000Z' FROM camera WHERE slug = '${slug}'`);
	sql(`INSERT OR IGNORE INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
	     SELECT v.id, 'still', 'e2e/${slug}.jpg', 'image/jpeg', 1000, '2098-06-01T12:00:02.000Z'
	     FROM visit v WHERE v.visit_key = 'v-${slug}'`);

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: `Pin box ${testInfo.project.name}` });
	await visit.getByRole('button', { name: /Pin/ }).click();
	await expect(visit.getByRole('button', { name: /Pinned/ })).toHaveAttribute('aria-pressed', 'true');
	await page.reload();
	await expect(visit.getByRole('button', { name: /Pinned/ })).toBeVisible();
	await visit.getByRole('button', { name: /Pinned/ }).click();
	await expect(visit.getByRole('button', { name: '📌 Pin' })).toBeVisible();
});

test('admins see storage use and can change the budget', async ({ page }, testInfo) => {
	// The budget is one global setting and projects run in parallel, so each
	// sets its own value and checks only that (no assumption about the start).
	const budget = testInfo.project.name === 'phone' ? '30' : '25';
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com&step_up=1`);
	await expect(page).toHaveURL('/');
	await page.goto('/admin/storage');
	await expect(page.getByTestId('storage-usage')).toContainText('GB used');
	await page.getByLabel('Budget (GB)').fill(budget);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByTestId('storage-note')).toHaveText('Budget saved.');
	// The save's own response shows its value, whatever the other project does after.
	await expect(page.getByTestId('storage-usage')).toContainText(`of ${budget}.0 GB used`);
});

test('signed-out visitors see no visits', async ({ page }) => {
	await page.goto('/');
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
	await expect(page.getByTestId('visit')).toHaveCount(0);
});

test('clicking a still opens it full size; arrows step through, Esc closes', async ({ page }, testInfo) => {
	const slug = `e2e-view-${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', 'View box ${testInfo.project.name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'v-${slug}', '2097-06-01T12:00:00.000Z' FROM camera WHERE slug = '${slug}'`);
	for (const n of [1, 2]) {
		sql(`INSERT OR IGNORE INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
		     SELECT v.id, 'still', 'e2e/${slug}-${n}.jpg', 'image/jpeg', 1000, '2097-06-01T12:0${n}:00.000Z'
		     FROM visit v WHERE v.visit_key = 'v-${slug}'`);
	}

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: `View box ${testInfo.project.name}` });
	const viewer = page.getByTestId('still-viewer');
	await expect(viewer).not.toBeVisible();
	await visit.getByRole('button', { name: /full size/ }).first().click();
	await expect(viewer).toBeVisible();
	await expect(page.getByTestId('still-viewer-caption')).toContainText('1 of 2');
	await page.keyboard.press('ArrowRight');
	await expect(page.getByTestId('still-viewer-caption')).toContainText('2 of 2');
	await viewer.getByRole('button', { name: 'Next →' }).click();
	await expect(page.getByTestId('still-viewer-caption')).toContainText('1 of 2');
	await page.keyboard.press('Escape');
	await expect(viewer).not.toBeVisible();
	// And the Close button works too.
	await visit.getByRole('button', { name: /full size/ }).nth(1).click();
	await expect(page.getByTestId('still-viewer-caption')).toContainText('2 of 2');
	await viewer.getByRole('button', { name: 'Close' }).click();
	await expect(viewer).not.toBeVisible();
});
