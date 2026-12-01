import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';

// A camera's local time and weather. The test server can't reach any
// weather service, so the weather answer is stubbed in the browser here;
// the server's own tests cover Open-Meteo, caching and privacy.
const DB = '../data/e2e.db';
const sql = (statement: string) => execFileSync('sqlite3', ['-cmd', '.timeout 5000', DB, statement]);

test('an admin sets the camera location; viewers see its time and weather in the About pop-up', async ({ page }, testInfo) => {
	const slug = `e2e-weather-${testInfo.project.name}`;
	const name = `Weather box ${testInfo.project.name}`;
	sql(`INSERT OR IGNORE INTO camera (slug, name, timezone) VALUES ('${slug}', '${name}', 'Asia/Tokyo')`);
	const id = String(sql(`SELECT id FROM camera WHERE slug = '${slug}'`)).trim();
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com&step_up=1`);
	await expect(page).toHaveURL('/');

	// No location yet: no "About" link for this camera.
	const status = page.getByTestId('camera-status').filter({ hasText: name });
	await expect(status.getByRole('button', { name: 'About this camera' })).toHaveCount(0);

	await page.goto('/admin/camera');
	await page.getByLabel('Camera', { exact: true }).selectOption({ label: name });
	await expect(page.getByTestId('camera-timezone')).toContainText('Asia/Tokyo');
	// Pasting "lat, lon" (as map apps copy it) fills in both boxes.
	await page.getByLabel('Latitude').focus();
	await page.evaluate(() => {
		const data = new DataTransfer();
		data.setData('text/plain', '35.71001, 139.81070');
		document.activeElement!.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
	});
	await expect(page.getByLabel('Latitude')).toHaveValue('35.71001');
	await expect(page.getByLabel('Longitude')).toHaveValue('139.81070');
	await page.getByRole('button', { name: 'Save location' }).click();
	await expect(page.getByTestId('location-note')).toContainText('Saved.');
	// Nonsense is refused.
	await page.getByLabel('Latitude').fill('north');
	await page.getByRole('button', { name: 'Save location' }).click();
	await expect(page.getByTestId('location-note')).toContainText('Enter both latitude and longitude');

	// A viewer's view, with a stubbed weather answer: rain, 5 °C, at night.
	await page.route(`**/api/cameras/${id}/conditions`, (route) =>
		route.fulfill({
			json: { timezone: 'Asia/Tokyo', weather: { temperature_c: 5.2, weather_code: 61, is_day: false } }
		})
	);
	await page.getByRole('link', { name: 'Visits' }).click();
	await status.getByRole('button', { name: 'About this camera' }).click();
	const conditions = page.getByTestId('about-dialog').getByTestId('camera-conditions');
	await expect(conditions).toContainText('at the camera');
	await expect(conditions).toContainText('41°F (5°C), light rain');
	// The time is Tokyo's, labeled since it isn't the viewer's zone.
	const tokyo = new Date().toLocaleTimeString([], { hour: 'numeric', timeZone: 'Asia/Tokyo' }).split(/\s/)[0];
	await expect(conditions).toContainText(tokyo);

	// Removing the location keeps the time, drops the weather.
	await page.keyboard.press('Escape');
	await page.goto('/admin/camera');
	await page.getByLabel('Camera', { exact: true }).selectOption({ label: name });
	await page.getByRole('button', { name: 'Remove location' }).click();
	await expect(page.getByTestId('location-note')).toContainText('Location removed.');
	await expect(page.getByLabel('Latitude')).toHaveValue('');
});
