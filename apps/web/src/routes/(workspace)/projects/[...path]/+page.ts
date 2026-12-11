import { error } from '@sveltejs/kit';
import { parseClickmanRoute } from '@clickman/dashboard';
import type { PageLoad } from './$types';

export const load: PageLoad = ({ params }) => {
  const route = parseClickmanRoute(params.path ? params.path.split('/') : []);
  if (!route) error(404, 'Unknown analytics page.');
  return { route };
};
