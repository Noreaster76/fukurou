// Single-page app: everything renders in the browser; the Rust server only
// serves the static files and the JSON API.
import { getMe } from "#lib/api.js";
import type { LayoutLoad } from "./$types";

export const ssr = false;
export const prerender = false;

// Who's signed in, loaded once for every page (`page.data.me`). After signing
// out or changing the profile, pages call `invalidateAll()` to refresh it.
export const load: LayoutLoad = async () => {
  try {
    return { me: await getMe(), failed: false };
  } catch {
    return { me: null, failed: true };
  }
};
