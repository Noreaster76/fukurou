// A friendly default name for a new passkey: "Gabe's Pixel 7", "Gabe's Mac".
//
// Chromium browsers expose User-Agent Client Hints (navigator.userAgentData),
// which on Android include the exact model; elsewhere we fall back to the
// platform from the user-agent string. Purely cosmetic — the name is editable.

type UAData = {
	platform?: string;
	mobile?: boolean;
	getHighEntropyValues?: (hints: string[]) => Promise<{ model?: string; platform?: string }>;
};

export async function deviceName(): Promise<string> {
	const uaData = (navigator as Navigator & { userAgentData?: UAData }).userAgentData;
	if (uaData?.getHighEntropyValues) {
		try {
			const { model, platform } = await uaData.getHighEntropyValues(['model', 'platform']);
			if (model) return model; // e.g. "Pixel 7" (Android only)
			if (platform) return platformName(platform);
		} catch {
			// Some browsers refuse high-entropy hints; fall through.
		}
	}
	return platformName(uaData?.platform ?? navigator.userAgent);
}

function platformName(s: string): string {
	if (/iPhone/i.test(s)) return 'iPhone';
	if (/iPad/i.test(s)) return 'iPad';
	if (/Android/i.test(s)) return 'Android phone';
	if (/Mac/i.test(s)) return 'Mac';
	if (/Win/i.test(s)) return 'Windows PC';
	if (/CrOS|Chrome OS/i.test(s)) return 'Chromebook';
	if (/Linux/i.test(s)) return 'Linux computer';
	return 'device';
}

/** "Gabe's Pixel 7" from a full name ("Gabe Heafitz") or an email address. */
export function possessive(nameOrEmail: string, device: string): string {
	const first = nameOrEmail.includes('@')
		? nameOrEmail.split('@')[0].split(/[._+-]/)[0]
		: nameOrEmail.trim().split(/\s+/)[0];
	const cap = first ? first[0].toUpperCase() + first.slice(1) : '';
	return cap ? `${cap}’s ${device}` : device;
}
