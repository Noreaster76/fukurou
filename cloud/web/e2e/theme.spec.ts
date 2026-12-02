import { expect, test } from '@playwright/test';

// Light/dark: follows the device by default; a choice on Profile sticks
// (on this device) and applies before the page draws.
const isDark = (page: import('@playwright/test').Page) =>
	page.evaluate(() => document.documentElement.classList.contains('dark'));

test('the theme follows the device, or a choice that sticks', async ({ page }, testInfo) => {
	await page.emulateMedia({ colorScheme: 'dark' });
	await page.goto(`/api/auth/dev-login?email=e2e-code-${testInfo.project.name}@example.com`);
	expect(await isDark(page), 'device is dark, choice is "system"').toBe(true);
	// The device switches while the page is open.
	await page.emulateMedia({ colorScheme: 'light' });
	await expect.poll(() => isDark(page)).toBe(false);

	await page.goto('/profile');
	const choices = page.getByRole('group', { name: 'Theme' });
	await expect(choices.getByRole('radio', { name: /Match this device/ })).toBeChecked();
	await expect(choices).toContainText('Follows this phone or computer’s own setting');
	await choices.getByRole('radio', { name: /Always dark/ }).click();
	expect(await isDark(page)).toBe(true);

	// Sticks across reloads, from the first paint (set before any app code).
	await page.reload();
	expect(await isDark(page)).toBe(true);
	await expect(choices.getByRole('radio', { name: /Always dark/ })).toBeChecked();
	// …and wins over the device.
	await page.emulateMedia({ colorScheme: 'light' });
	expect(await isDark(page)).toBe(true);

	await choices.getByRole('radio', { name: /Always light/ }).click();
	await page.emulateMedia({ colorScheme: 'dark' });
	expect(await isDark(page)).toBe(false);

	// Back to following the device.
	await choices.getByRole('radio', { name: /Match this device/ }).click();
	expect(await isDark(page)).toBe(true);
});

test('signed-out pages follow the device too', async ({ page }) => {
	await page.emulateMedia({ colorScheme: 'dark' });
	await page.goto('/');
	expect(await isDark(page)).toBe(true);
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
});
