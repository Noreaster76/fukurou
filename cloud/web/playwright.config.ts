import { defineConfig, devices } from '@playwright/test';

// End-to-end tests: a real browser against the real stack — the built Svelte
// app served by the Rust server, talking to Postgres. Needs the dev database
// running (`docker compose -f compose.dev.yml up -d` in cloud/).
//
//   npm run test:e2e
export default defineConfig({
	testDir: 'e2e',
	fullyParallel: true,
	forbidOnly: !!process.env.CI,
	retries: process.env.CI ? 1 : 0,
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
		// Build the front end, then run the Rust server on a separate port so it
		// doesn't collide with a dev server on :3000.
		command: 'npm run build && cd .. && PORT=3001 cargo run --quiet',
		url: 'http://localhost:3001/healthz',
		reuseExistingServer: !process.env.CI,
		timeout: 300_000,
		stdout: 'ignore',
		stderr: 'pipe'
	}
});
