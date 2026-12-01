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

export function describeWeather(code: number, isDay: boolean): { text: string; icon: string } {
	const [text, day, night] = CODES[code] ?? ['', '🌡️'];
	return { text, icon: isDay ? day : (night ?? day) };
}

/** "41°F (5°C)" for US viewers, "5°C (41°F)" elsewhere. */
export function formatTemperature(celsius: number, locale = typeof navigator === 'undefined' ? 'en-US' : navigator.language): string {
	const c = `${Math.round(celsius)}°C`;
	const f = `${Math.round((celsius * 9) / 5 + 32)}°F`;
	return /-(US|LR|MM)$/i.test(locale) || locale === 'en' ? `${f} (${c})` : `${c} (${f})`;
}
