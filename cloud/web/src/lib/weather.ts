// WMO weather codes (as Open-Meteo reports them) in plain words, with an icon.

const CODES: Record<number, [string, string, string?]> = {
	// code: [description, day icon, night icon]
	0: ['clear', '☀️', '🌙'],
	1: ['mostly clear', '🌤️', '🌙'],
	2: ['partly cloudy', '⛅', '☁️'],
	3: ['overcast', '☁️'],
	45: ['fog', '🌫️'],
	48: ['freezing fog', '🌫️'],
	51: ['light drizzle', '🌦️', '🌧️'],
	53: ['drizzle', '🌦️', '🌧️'],
	55: ['heavy drizzle', '🌧️'],
	56: ['freezing drizzle', '🌧️'],
	57: ['freezing drizzle', '🌧️'],
	61: ['light rain', '🌦️', '🌧️'],
	63: ['rain', '🌧️'],
	65: ['heavy rain', '🌧️'],
	66: ['freezing rain', '🌧️'],
	67: ['freezing rain', '🌧️'],
	71: ['light snow', '🌨️'],
	73: ['snow', '🌨️'],
	75: ['heavy snow', '❄️'],
	77: ['snow grains', '🌨️'],
	80: ['light showers', '🌦️', '🌧️'],
	81: ['showers', '🌧️'],
	82: ['heavy showers', '🌧️'],
	85: ['snow showers', '🌨️'],
	86: ['heavy snow showers', '❄️'],
	95: ['thunderstorm', '⛈️'],
	96: ['thunderstorm with hail', '⛈️'],
	99: ['thunderstorm with hail', '⛈️']
};

const SYNODIC_DAYS = 29.530588853;
// A known new moon: 6 January 2000, 18:14 UTC.
const NEW_MOON = Date.UTC(2000, 0, 6, 18, 14);
const PHASES: [string, string][] = [
	['🌑', 'new moon'],
	['🌒', 'waxing crescent moon'],
	['🌓', 'first quarter moon'],
	['🌔', 'waxing gibbous moon'],
	['🌕', 'full moon'],
	['🌖', 'waning gibbous moon'],
	['🌗', 'last quarter moon'],
	['🌘', 'waning crescent moon']
];

/** The moon's phase on `date` (as seen from the northern hemisphere), to
 * within a few hours — plenty for an icon. */
export function moonPhase(date: Date): { icon: string; name: string } {
	const days = (date.getTime() - NEW_MOON) / 86_400_000;
	const age = ((days % SYNODIC_DAYS) + SYNODIC_DAYS) % SYNODIC_DAYS;
	const [icon, name] = PHASES[Math.round((age / SYNODIC_DAYS) * 8) % 8];
	return { icon, name };
}

/** Words and an icon for the weather. On a clear or mostly clear night the
 * icon is the moon's actual phase. */
export function describeWeather(
	code: number,
	isDay: boolean,
	date = new Date()
): { text: string; icon: string; iconLabel?: string } {
	const [text, day, night] = CODES[code] ?? ['', '🌡️'];
	if (!isDay && (code === 0 || code === 1)) {
		const moon = moonPhase(date);
		return { text, icon: moon.icon, iconLabel: moon.name };
	}
	return { text, icon: isDay ? day : (night ?? day) };
}

/** "41°F (5°C)" for US viewers, "5°C (41°F)" elsewhere. */
export function formatTemperature(celsius: number, locale = typeof navigator === 'undefined' ? 'en-US' : navigator.language): string {
	const c = `${Math.round(celsius)}°C`;
	const f = `${Math.round((celsius * 9) / 5 + 32)}°F`;
	return /-(US|LR|MM)$/i.test(locale) || locale === 'en' ? `${f} (${c})` : `${c} (${f})`;
}
