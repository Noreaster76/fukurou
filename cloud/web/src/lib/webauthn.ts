// Browser side of passkeys (WebAuthn). The server sends challenges as JSON
// with base64url-encoded binary fields; the browser API wants ArrayBuffers,
// and returns credentials we send back as JSON. Modern browsers convert
// natively (parse*OptionsFromJSON / toJSON); the fallbacks below cover the
// rest.

type Json = Record<string, unknown>;

function fromB64url(s: string): ArrayBuffer {
	const b64 = s.replace(/-/g, '+').replace(/_/g, '/').padEnd(Math.ceil(s.length / 4) * 4, '=');
	const bin = atob(b64);
	const bytes = new Uint8Array(bin.length);
	for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
	return bytes.buffer;
}

function toB64url(buf: ArrayBuffer | null): string | null {
	if (!buf) return null;
	let bin = '';
	for (const b of new Uint8Array(buf)) bin += String.fromCharCode(b);
	return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

const PKC = globalThis.PublicKeyCredential as
	| (typeof PublicKeyCredential & {
			parseCreationOptionsFromJSON?: (o: Json) => PublicKeyCredentialCreationOptions;
			parseRequestOptionsFromJSON?: (o: Json) => PublicKeyCredentialRequestOptions;
	  })
	| undefined;

export const passkeysSupported = typeof PKC === 'function';

function creationOptions(o: Json): PublicKeyCredentialCreationOptions {
	if (PKC?.parseCreationOptionsFromJSON) return PKC.parseCreationOptionsFromJSON(o);
	const opts = o as unknown as PublicKeyCredentialCreationOptions & Json;
	const user = o.user as Json;
	return {
		...opts,
		challenge: fromB64url(o.challenge as string),
		user: { ...(user as unknown as PublicKeyCredentialUserEntity), id: fromB64url(user.id as string) },
		excludeCredentials: ((o.excludeCredentials as Json[]) ?? []).map((c) => ({
			...(c as unknown as PublicKeyCredentialDescriptor),
			id: fromB64url(c.id as string)
		}))
	};
}

function requestOptions(o: Json): PublicKeyCredentialRequestOptions {
	if (PKC?.parseRequestOptionsFromJSON) return PKC.parseRequestOptionsFromJSON(o);
	const opts = o as unknown as PublicKeyCredentialRequestOptions & Json;
	return {
		...opts,
		challenge: fromB64url(o.challenge as string),
		allowCredentials: ((o.allowCredentials as Json[]) ?? []).map((c) => ({
			...(c as unknown as PublicKeyCredentialDescriptor),
			id: fromB64url(c.id as string)
		}))
	};
}

function credentialJson(cred: PublicKeyCredential): Json {
	const toJSON = (cred as { toJSON?: () => unknown }).toJSON;
	if (typeof toJSON === 'function') return toJSON.call(cred) as Json;
	const r = cred.response as AuthenticatorAttestationResponse & AuthenticatorAssertionResponse;
	const response: Json = { clientDataJSON: toB64url(r.clientDataJSON) };
	if ('attestationObject' in r) response.attestationObject = toB64url(r.attestationObject);
	if ('authenticatorData' in r) {
		response.authenticatorData = toB64url(r.authenticatorData);
		response.signature = toB64url(r.signature);
		response.userHandle = toB64url(r.userHandle);
	}
	return { id: cred.id, rawId: toB64url(cred.rawId), type: cred.type, response, extensions: {} };
}

/** Create a passkey from the server's `{ publicKey: … }` creation options. */
export async function createPasskey(options: { publicKey: Json }): Promise<Json> {
	const cred = await navigator.credentials.create({ publicKey: creationOptions(options.publicKey) });
	if (!cred) throw new Error('No passkey was created.');
	return credentialJson(cred as PublicKeyCredential);
}

/** Sign the server's `{ publicKey: … }` challenge with an existing passkey. */
export async function usePasskey(options: { publicKey: Json }): Promise<Json> {
	const cred = await navigator.credentials.get({ publicKey: requestOptions(options.publicKey) });
	if (!cred) throw new Error('No passkey was used.');
	return credentialJson(cred as PublicKeyCredential);
}
