// Applies the light/dark theme before the page draws (no flash of the wrong
// one). Loaded as a file, not inline, because the site's security policy
// allows no inline scripts. The choice — "light", "dark" or "system" (the
// default) — is kept per device in localStorage; src/lib/theme.ts changes it.
(function () {
	var query = window.matchMedia('(prefers-color-scheme: dark)');
	function choice() {
		try {
			return localStorage.getItem('fukurou-theme') || 'system';
		} catch (e) {
			return 'system';
		}
	}
	function apply() {
		var c = choice();
		var dark = c === 'dark' || (c === 'system' && query.matches);
		document.documentElement.classList.toggle('dark', dark);
		document.documentElement.style.colorScheme = dark ? 'dark' : 'light';
	}
	apply();
	// Follow the device when it switches (e.g. at sunset), if set to "system".
	query.addEventListener('change', apply);
	window.addEventListener('storage', function (e) {
		if (e.key === 'fukurou-theme') apply();
	});
	window.__fukurouApplyTheme = apply;
})();
