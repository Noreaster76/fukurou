import { expect as baseExpect, test, type Page } from '@playwright/test';

// Passkey ceremonies (a check, then an enrollment) can take longer than the
// default 5 s when the machine is busy; one flaky failure seen on a run that
// took minutes overall. Give these assertions more room.
const expect = baseExpect.configure({ timeout: 15_000 });

// Passkeys, exercised for real: Chromium's DevTools protocol attaches a
// virtual authenticator (like a built-in Touch ID that always says yes).
// Returns a function that removes it again (to simulate switching devices).
async function addVirtualAuthenticator(page: Page): Promise<() => Promise<void>> {
	const cdp = await page.context().newCDPSession(page);
	await cdp.send('WebAuthn.enable');
	const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', {
		options: {
			protocol: 'ctap2',
			transport: 'internal',
			hasResidentKey: true,
			hasUserVerification: true,
			isUserVerified: true,
			automaticPresenceSimulation: true
		}
	});
	return async () => {
		await cdp.send('WebAuthn.removeVirtualAuthenticator', { authenticatorId });
	};
}

/** Sign out and wait until it has really happened (navigating away too soon
 * can cancel the sign-out request). */
async function signOut(page: Page) {
	await page.goto('/profile');
	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(page.getByRole('link', { name: 'Sign in with Google' })).toBeVisible();
}

/** Sign in (dev shortcut) and open the admin Security tab. */
async function signInTo(page: Page, admin: string) {
	await page.goto(`/api/auth/dev-login?email=${admin}`);
	await expect(page).toHaveURL('/');
	await page.goto('/admin/security');
}

test('an admin enrolls a passkey, then steps up with it in a new session', async ({ page }, testInfo) => {
	const admin = `e2e-passkey-${testInfo.project.name}@example.com`;
	const removeLaptop = await addVirtualAuthenticator(page);
	await signInTo(page, admin);

	const status = page.getByTestId('step-up-status');
	await expect(status).toHaveText('Admin actions need a passkey. Add one to continue.');
	// The suggested name uses the person and the device (e2e emails have no
	// display name, so the email's first part stands in).
	await expect(page.getByLabel('Add a passkey')).toHaveValue(/^E2e’s \S/);

	// Enroll: counts as a step-up.
	await page.getByLabel('Add a passkey').fill('Test key');
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByTestId('security-note')).toHaveText('Passkey added.');
	await expect(page.getByTestId('passkey-list')).toContainText('Test key');
	await expect(status).toContainText('Admin actions unlocked until');

	// A fresh session starts locked…
	await signOut(page);
	await signInTo(page, admin);
	await expect(status).toContainText('Admin actions are locked');

	// …and the passkey unlocks it.
	await page.getByRole('button', { name: 'Verify with passkey' }).click();
	await expect(page.getByTestId('security-note')).toHaveText('Verified.');
	await expect(status).toContainText('Admin actions unlocked until');
	await expect(page.getByTestId('passkey-list')).toContainText('last used');

	// In a locked session, Add first checks the existing passkey
	// automatically. This device already holds that passkey, so enrolling it
	// again is refused, with a plain-language message.
	await signOut(page);
	await signInTo(page, admin);
	await expect(status).toContainText('Admin actions are locked');
	await page.getByLabel('Add a passkey').fill('Duplicate');
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByTestId('security-note')).toContainText('This device already has one of your fukurō passkeys');
	await expect(status).toContainText('Admin actions unlocked until');

	// A second device (another virtual authenticator) can be added while
	// unlocked — like adding a phone after a laptop.
	await removeLaptop();
	await addVirtualAuthenticator(page);
	await page.getByLabel('Add a passkey').fill('Phone');
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByTestId('security-note')).toHaveText('Passkey added.');
	await expect(page.getByTestId('passkey-list')).toContainText('Phone');

	// Removing them (allowed while unlocked) returns to "add one".
	await page.getByRole('button', { name: 'Remove' }).first().click();
	await expect(page.getByTestId('security-note')).toHaveText('Passkey removed.');
	// Wait for the list to refresh (the note appears first).
	await expect(page.getByRole('button', { name: 'Remove' })).toHaveCount(1);
	await page.getByRole('button', { name: 'Remove' }).click();
	await expect(page.getByTestId('security-note')).toHaveText('Passkey removed.');
	await expect(page.getByTestId('passkey-list')).toHaveCount(0);
});

test('signed-out visitors see no admin panels', async ({ page }) => {
	// (A viewer-role check comes with the invite pages, which can create one.)
	for (const path of ['/admin/security', '/admin/email', '/admin/storage', '/admin/users']) {
		await page.goto(path);
		await expect(page.getByText('Admins only')).toBeVisible();
		await expect(page.getByTestId('step-up-status')).toHaveCount(0);
		await expect(page.getByTestId('email-status')).toHaveCount(0);
	}
});
