import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';

// The e2e server has no bucket, so visits are added straight to its SQLite
// database (the device API's own tests cover uploads). Each browser project
// uses its own camera so parallel runs don't collide.
const DB = '../data/e2e.db';
const sql = (statement: string) => execFileSync('sqlite3', [DB, statement]);

test('signed-in people see visits, newest first', async ({ page }, testInfo) => {
	const slug = `e2e-${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', 'Test box ${testInfo.project.name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at, ended_at, label)
	     SELECT id, 'v-${slug}', '2099-01-01T12:00:00.000Z', '2099-01-01T12:30:00.000Z', 'bird' FROM camera WHERE slug = '${slug}'`);

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: `Test box ${testInfo.project.name}` });
	await expect(visit).toBeVisible();
	await expect(visit).toContainText('30 minutes · bird');
	await expect(visit).toContainText('No clips or stills yet.');
});

test('signed-out visitors see no visits', async ({ page }) => {
	await page.goto('/');
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
	await expect(page.getByTestId('visit')).toHaveCount(0);
});
