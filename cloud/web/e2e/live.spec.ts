import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';

// Live view, with this test playing the Pi's part: real MPEG-TS chunks made
// with ffmpeg, uploaded with a device token. (Playwright's Chromium can't
// decode H.264, so this checks the flow — ask, stream, playlist, chunks —
// not the picture.)
const DB = '../data/e2e.db';
const sql = (statement: string) => execFileSync('sqlite3', ['-cmd', '.timeout 5000', DB, statement]);
const hasFfmpeg = (() => {
	try {
		execFileSync('ffmpeg', ['-version']);
		return true;
	} catch {
		return false;
	}
})();

function chunks(): Buffer[] {
	const dir = mkdtempSync(join(tmpdir(), 'fukurou-live-'));
	execFileSync('ffmpeg', [
		...['-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=320x180:rate=8:duration=6'],
		...['-c:v', 'libx264', '-g', '16', '-pix_fmt', 'yuv420p', '-f', 'segment', '-segment_time', '2'],
		...['-segment_format', 'mpegts', join(dir, 'seg%d.ts')]
	]);
	const files = readdirSync(dir).sort().map((f) => readFileSync(join(dir, f)));
	rmSync(dir, { recursive: true });
	return files;
}

test('Watch live: the Pi is asked, chunks flow, and the player loads them', async ({ page, request }, testInfo) => {
	test.skip(!hasFfmpeg, 'needs ffmpeg to make video chunks');
	const slug = `e2e-live-${testInfo.project.name}`;
	const name = `Live box ${testInfo.project.name}`;
	const token = `fkd_e2e_live_${testInfo.project.name}`;
	const hash = createHash('sha256').update(token).digest('hex');
	sql(`INSERT OR IGNORE INTO camera (slug, name, checked_in_at, streaming_at)
	     VALUES ('${slug}', '${name}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))`);
	sql(`INSERT OR IGNORE INTO device_token (camera_id, token_hash) SELECT id, '${hash}' FROM camera WHERE slug = '${slug}'`);
	const device = { Authorization: `Bearer ${token}` };

	// The page offers live view for one camera; make it this test's camera
	// (the shared test database has others).
	await page.route('**/api/cameras', async (route) => {
		const res = await route.fetch();
		const body = await res.json();
		body.cameras = body.cameras.filter((c: { name: string }) => c.name === name);
		await route.fulfill({ response: res, json: body });
	});
	await page.goto(`/api/auth/dev-login?email=e2e-users-${testInfo.project.name}@example.com`);
	const watch = page.getByRole('button', { name: 'Watch live' });
	const live = page.getByTestId('live-view');
	await expect(watch).toBeVisible();
	await expect(live).toHaveCount(0);

	// The Pi is waiting; pressing "Watch live" wakes it.
	const wanted = request.get('/api/device/live?wait=10', { headers: device });
	await watch.click();
	expect(await (await wanted).json()).toEqual({ wanted: true });
	await expect(live.getByTestId('live-note')).toContainText('Connecting to the camera');

	// The Pi streams; the page switches to the player, which loads chunks.
	const segmentRequest = page.waitForRequest(/\/live\/\d+\.ts$/);
	for (const chunk of chunks()) {
		const res = await request.post('/api/device/live/segment?session=e2e&duration=2', { headers: device, data: chunk });
		expect(await res.json()).toEqual({ wanted: true });
	}
	await expect(live).toHaveAttribute('data-phase', 'live');
	await expect(live.getByTestId('live-note')).toContainText('5–10 seconds');
	await segmentRequest;

	// Stop: back to the button.
	await page.getByRole('button', { name: 'Stop live' }).click();
	await expect(live).toHaveCount(0);
	await expect(watch).toBeVisible();
});
