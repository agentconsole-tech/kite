import { createServerClient } from '@supabase/ssr';
export const createClient = () => createServerClient('', '', {} as never);
