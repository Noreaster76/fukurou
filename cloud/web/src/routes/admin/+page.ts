import { redirect } from "@sveltejs/kit";

// /admin opens on the Users tab.
export const load = () => {
  redirect(307, "/admin/users");
};
