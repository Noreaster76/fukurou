<svelte:head>
	<title>Privacy · fukurō</title>
</svelte:head>

<main class="mx-auto flex max-w-2xl flex-col gap-4 p-4 py-10 leading-relaxed">
	<h1 class="text-3xl font-semibold tracking-tight">Privacy</h1>
	<p class="text-muted-foreground text-sm">Last updated 2 December 2026</p>

	<p>
		fukurō is a private, invitation-only website for watching a backyard nest-box camera. It is
		run by its owner for themselves and the people they invite. This page explains what it stores
		and why.
	</p>

	<h2 class="mt-4 text-xl font-semibold">What we store</h2>
	<ul class="list-disc space-y-1 pl-6">
		<li>
			<strong>Your account:</strong> the email address you were invited with, your role, and — if you
			sign in with Google — your name as Google reports it. You can set a different display name on
			your Profile page.
		</li>
		<li>
			<strong>Sign-in activity:</strong> when you first signed in and were last active, plus a session
			cookie that keeps you signed in. Sign-in codes are stored only in a scrambled (hashed) form and
			expire after 10 minutes.
		</li>
		<li>
			<strong>Alert settings:</strong> whether you want email and/or notifications for each camera
			(both off until you turn them on), and when you were last alerted.
		</li>
		<li>
			<strong>Notification addresses:</strong> if you turn on notifications on a device, the
			address your browser gives for delivering them there (issued by your browser’s maker — Google,
			Apple, Mozilla or Microsoft) and the keys for encrypting them. Notifications travel through
			that company’s push service, encrypted so that it can’t read them. Turning notifications off
			deletes the address.
		</li>
		<li>
			<strong>The camera’s location:</strong> if the owner sets it, for showing the camera’s local time
			and weather. Only admins see the coordinates. To get the weather, this site (never your browser)
			sends Open-Meteo, a free weather service, the location rounded to about 1 km.
		</li>
		<li>
			<strong>Share links:</strong> when you share a clip or still, which item, who made the link, and
			when it expires (after 7 days). Opens aren’t tracked. Anyone with a link can view and download
			that one item, without signing in, until it expires or is turned off; it stops working if its
			creator loses access. Chat apps may show a preview picture with the link (and may keep it).
		</li>
		<li>
			<strong>Nest-box footage:</strong> video clips and still images from the camera, which shows
			only the inside of the nest box.
		</li>
	</ul>

	<h2 class="mt-4 text-xl font-semibold">Google sign-in and Gmail</h2>
	<p>
		“Sign in with Google” is used only to confirm your email address. fukurō does not access your
		Google account otherwise.
	</p>
	<p>
		The site’s owner has separately allowed fukurō to <em>send</em> email from the owner’s Gmail
		account (Google’s send-only permission), for sign-in codes, invitations and activity alerts.
		fukurō cannot read anyone’s email. That permission is stored encrypted and can be revoked at
		any time from the owner’s Google account settings.
	</p>

	<h2 class="mt-4 text-xl font-semibold">What we don’t do</h2>
	<p>
		No advertising, no analytics or tracking scripts, and no selling or sharing of your
		information. Data is shared only with the services needed to run the site: Fly.io (hosting),
		Tigris (storage for footage and backups), Google (sign-in and sending email), Open-Meteo (weather
		at the camera’s approximate location; nothing about you), and — only if
		you turn on notifications — your browser maker’s push service.
	</p>

	<h2 class="mt-4 text-xl font-semibold">Removing your data</h2>
	<p>
		You can turn alerts and notifications off at any time on your Profile page. Ask the person who
		invited you to remove your account; your access ends immediately, and your
		details can be deleted on request.
	</p>

	<p class="mt-6"><a class="underline" href="/">← Back to fukurō</a></p>
</main>
