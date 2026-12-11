import { Router } from 'express';
import mongoose from 'mongoose';
export const notes = Router();
notes.get('/', list);
notes.post('/', create);
notes.delete('/:id', remove);

// Not routes: other objects have .get and .post too.
const client = axios.create();
await client.post('/remote/thing', {});
await axios.get('/remote/other');
cache.get('/key');
