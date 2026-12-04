import { defineConfig, devices } from '@playwright/test';

// End-to-end tests: a real browser against the real stack — the built Svelte
// app served by the Rust server, with its own fresh SQLite database
// (data/e2e.db). Runs in CI on every pull request too.
//
//   npm run test:e2e
export default defineConfig({
	testDir: 'e2e',
	fullyParallel: true,
	forbidOnly: !!process.env.CI,
	retries: process.env.CI ? 1 : 0,
	// In CI, also report failures as GitHub annotations (readable without
	// signing in) and keep the full HTML report as an artifact.
	reporter: process.env.CI ? [['github'], ['list'], ['html', { open: 'never' }]] : 'list',
	use: {
		baseURL: 'http://localhost:3001',
		trace: 'retain-on-failure'
	},
	projects: [
		{ name: 'desktop', use: { ...devices['Desktop Chrome'] } },
		// Most viewers will be on phones.
		{ name: 'phone', use: { ...devices['Pixel 7'] } }
	],
	webServer: {
		// Build the front end; start from a fresh test database with one invited
		// admin; run the Rust server on :3001 (so it doesn't collide with a dev
		// server on :3000) with the dev-only sign-in shortcut enabled.
		command:
			'npm run build && cd .. && rm -f data/e2e.db* && ' +
			// SQLX_OFFLINE: compile-time SQL checks use the saved .sqlx/ metadata,
			// not this (still empty) test database.
			// OPEN_METEO_URL: nothing listens there, so tests never call the real weather service.
			'export DATABASE_URL=sqlite://data/e2e.db PORT=3001 DEV_LOGIN=1 SQLX_OFFLINE=true OPEN_METEO_URL=http://127.0.0.1:9 && ' +
			'cargo run --quiet -- create-admin e2e-admin@example.com && ' +
			// One account per browser project for the email-code test, so parallel
			// runs don’t read each other’s codes.
			'cargo run --quiet -- create-admin e2e-code-desktop@example.com && ' +
			'cargo run --quiet -- create-admin e2e-code-phone@example.com && ' +
			'cargo run --quiet -- create-admin e2e-passkey-desktop@example.com && ' +
			'cargo run --quiet -- create-admin e2e-passkey-phone@example.com && ' +
			'cargo run --quiet -- create-admin e2e-users-desktop@example.com && ' +
			'cargo run --quiet -- create-admin e2e-users-phone@example.com && cargo run --quiet',
		url: 'http://localhost:3001/healthz',
		reuseExistingServer: !process.env.CI,
		timeout: 300_000,
		stdout: 'ignore',
		stderr: 'pipe'
	}
});
