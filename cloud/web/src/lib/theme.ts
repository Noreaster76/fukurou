// The light/dark theme choice, per device. static/theme.js applies it
// before the page draws; this reads and changes it.
export type Theme = 'system' | 'light' | 'dark';
const KEY = 'fukurou-theme';

export function getTheme(): Theme {
	try {
		const t = localStorage.getItem(KEY);
		return t === 'light' || t === 'dark' ? t : 'system';
	} catch {
		return 'system';
	}
}

export function setTheme(theme: Theme) {
	try {
		if (theme === 'system') localStorage.removeItem(KEY);
		else localStorage.setItem(KEY, theme);
	} catch {
		// Storage blocked (e.g. private mode): applies for this page only.
	}
	const apply = (window as { __fukurouApplyTheme?: () => void }).__fukurouApplyTheme;
	if (apply) apply();
	else {
		const dark = theme === 'dark' || (theme === 'system' && matchMedia('(prefers-color-scheme: dark)').matches);
		document.documentElement.classList.toggle('dark', dark);
	}
}
