import { env } from '$env/dynamic/private';
import type { PageServerLoad } from './$types';

// runs on the server for every request, so the version is in the first HTML response
export const load: PageServerLoad = async ({ fetch }) => {
  // API_URL comes from the environment the Forkfile sets; the browser never sees it
  const res = await fetch(`${env.API_URL}/api/db`);
  const { version }: { version: string } = await res.json();
  return { version };
};
