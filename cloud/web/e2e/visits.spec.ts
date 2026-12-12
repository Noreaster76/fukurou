import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';

// The e2e server has no bucket, so visits are added straight to its SQLite
// database (the device API's own tests cover uploads). Each browser project
// uses its own camera so parallel runs don't collide.
const DB = '../data/e2e.db';
// .timeout: wait (up to 5 s) if the server or the other project is writing,
// instead of failing at once with "database is locked".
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

test('signed-in people see visits, newest first', async ({ page }, testInfo) => {
	const slug = `e2e-${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', 'Test box ${testInfo.project.name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at, ended_at, label)
	     SELECT id, 'v-${slug}', '2099-01-01T12:00:00.000Z', '2099-01-01T12:30:00.000Z', 'bird' FROM camera WHERE slug = '${slug}'`);

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: `Test box ${testInfo.project.name}` });
	await expect(visit).toBeVisible();
	// The detector's raw label ("bird", or "cat" for an owl seen from above) isn't shown.
	await expect(visit).toContainText('30 minutes · animal detected');
	await expect(visit).not.toContainText('bird');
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

test('browse visits by date: the calendar marks days with visits, then narrow to an hour', async ({ page }, testInfo) => {
	// Two visits on a day of this month (one per project, so they don't mix),
	// at 10:15 and 14:40 in the browser's (= this machine's) time zone.
	const now = new Date();
	const dayOfMonth = testInfo.project.name === 'phone' ? 3 : 2;
	const at = (h: number, m: number) => new Date(now.getFullYear(), now.getMonth(), dayOfMonth, h, m).toISOString();
	const slug = `e2e-cal-${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', 'Calendar box ${testInfo.project.name}')`);
	for (const [key, time] of [['morning', at(10, 15)], ['afternoon', at(14, 40)]]) {
		sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
		     SELECT id, '${slug}-${key}', '${time}' FROM camera WHERE slug = '${slug}'`);
	}

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	await page.getByRole('button', { name: 'Browse by date' }).click();
	const calendar = page.getByTestId('visit-calendar');
	const day = calendar.getByRole('button', { name: /: 2 visits$/ }).filter({ hasText: String(dayOfMonth) });
	await expect(day).toBeEnabled();
	// A day with no visits can't be picked (the 1st has none in these tests).
	await expect(calendar.getByTestId('calendar-day').first()).toBeDisabled();

	await day.click();
	await expect(page.getByTestId('visit-filter')).toContainText('Showing');
	const mine = page.getByTestId('visit').filter({ hasText: `Calendar box ${testInfo.project.name}` });
	await expect(mine).toHaveCount(2);

	// The hour strip: only 10 AM and 2 PM have visits; narrow to 10 AM.
	const strip = page.getByTestId('hour-strip');
	await expect(strip.getByRole('button', { name: /: 1 visit$/ })).toHaveCount(2);
	await strip.getByRole('button', { name: /^10.*: 1 visit$/ }).click();
	await expect(mine).toHaveCount(1);

	// Back to the latest visits.
	await page.getByRole('button', { name: 'Show latest' }).click();
	await expect(page.getByTestId('visit-filter')).toHaveCount(0);
});

test('the Visits page says whether each camera is working', async ({ page }, testInfo) => {
	const slug = `e2e-health-${testInfo.project.name}`;
	const name = `Health box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	const status = page.getByTestId('camera-status').filter({ hasText: name });
	const set = (checkedIn: string, streaming: string) =>
		sql(`UPDATE camera SET checked_in_at = ${checkedIn}, streaming_at = ${streaming} WHERE slug = '${slug}'`);
	const ago = (m: number) => `strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-${m} minutes')`;

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	await expect(status).toContainText('not connected yet');

	set(ago(1), ago(1));
	await page.reload();
	await expect(status).toHaveAttribute('data-tone', 'ok');
	await expect(status).toContainText('camera working');

	set(ago(1), ago(90));
	await page.reload();
	await expect(status).toHaveAttribute('data-tone', 'warn');
	await expect(status).toContainText('no video from the camera since 2 hours ago');

	set(ago(30), ago(30));
	await page.reload();
	await expect(status).toHaveAttribute('data-tone', 'down');
	await expect(status).toContainText('offline — last heard from 30 min ago');
});

test('motion-only visits are hidden unless asked for', async ({ page }, testInfo) => {
	const slug = `e2e-motion-${testInfo.project.name}`;
	const name = `Motion box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'motion-${slug}', '2095-06-01T12:00:00.000Z' FROM camera WHERE slug = '${slug}'`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'animal-${slug}', '2095-06-01T11:00:00.000Z' FROM camera WHERE slug = '${slug}'`);

	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const mine = page.getByTestId('visit').filter({ hasText: name });
	await expect(mine).toHaveCount(1);
	await expect(mine).toContainText('animal detected');

	const showAll = page.getByLabel(/Also show motion-only visits/);
	await showAll.check();
	await expect(mine).toHaveCount(2);
	await expect(mine.first()).toContainText('motion only');
	// Remembered on this device.
	await page.reload();
	await expect(showAll).toBeChecked();
	await expect(mine).toHaveCount(2);
	await showAll.uncheck();
	await expect(mine).toHaveCount(1);
});

test('admins can delete a visit (two clicks); viewers see no such button', async ({ page }, testInfo) => {
	const slug = `e2e-delete-${testInfo.project.name}`;
	const name = `Delete box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'v-${slug}', '2094-06-01T12:00:00.000Z' FROM camera WHERE slug = '${slug}'`);

	// A viewer: no Delete button.
	const viewer = `delete-viewer-${testInfo.project.name}@example.com`;
	sql(`INSERT OR IGNORE INTO app_user (email, role) VALUES ('${viewer}', 'viewer')`);
	await page.goto(`/api/auth/dev-login?email=${viewer}`);
	const visit = page.getByTestId('visit').filter({ hasText: name });
	await expect(visit).toBeVisible();
	await expect(visit.getByRole('button', { name: /Delete visit/ })).toHaveCount(0);

	// An admin (passkey check done): two clicks, and it's gone.
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com&step_up=1`);
	await visit.getByRole('button', { name: 'Delete visit' }).click();
	await visit.getByRole('button', { name: 'Really delete this visit?' }).click();
	await expect(visit).toHaveCount(0);
	await page.reload();
	await expect(page.getByTestId('visit').filter({ hasText: name })).toHaveCount(0);
});

test('a visit with strong motion after dark shows among the animals, labeled as such', async ({ page }, testInfo) => {
	const slug = `e2e-night-${testInfo.project.name}`;
	const name = `Night box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at, night_motion_at)
	     SELECT id, 'motion-${slug}', '2093-06-01T08:00:00.000Z', '2093-06-01T08:00:10.000Z' FROM camera WHERE slug = '${slug}'`);
	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: name });
	await expect(visit).toBeVisible(); // shown without ticking "also show motion-only visits"
	await expect(visit).toContainText('movement after dark');
});

test('clips and stills list Pin before Share', async ({ page }, testInfo) => {
	const slug = `e2e-order-${testInfo.project.name}`;
	const name = `Order box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name) VALUES ('${slug}', '${name}')`);
	sql(`INSERT OR IGNORE INTO visit (camera_id, visit_key, started_at)
	     SELECT id, 'v-${slug}', '2101-06-01T12:00:00.000Z' FROM camera WHERE slug = '${slug}'`);
	for (const [kind, type, ext] of [['arrival_clip', 'video/mp4', 'mp4'], ['still', 'image/jpeg', 'jpg']]) {
		sql(`INSERT OR IGNORE INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
		     SELECT v.id, '${kind}', 'e2e/${slug}.${ext}', '${type}', 1000, '2101-06-01T12:00:02.000Z'
		     FROM visit v WHERE v.visit_key = 'v-${slug}'`);
	}
	await page.goto('/api/auth/dev-login?email=e2e-admin@example.com');
	const visit = page.getByTestId('visit').filter({ hasText: name });
	for (const figure of [visit.locator('figure:has(video)'), visit.locator('figure:has(img)')]) {
		// toHaveText with a list waits, and checks both the buttons and their order.
		await expect(figure.getByRole('button', { name: /^\S+ (Pin|Share)$/ })).toHaveText([/Pin$/, /Share$/]);
	}
});

