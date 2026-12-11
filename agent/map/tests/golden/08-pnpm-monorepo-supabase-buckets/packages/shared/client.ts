import { createClient } from '@supabase/supabase-js';
export const s = createClient('', '');
export const up = () => s.storage.createBucket('uploads', { public: true });
