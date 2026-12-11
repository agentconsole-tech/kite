import express from 'express';
import cors from 'cors';
import { notes } from './notes.routes';
const app = express();
app.use(cors());
app.use('/notes', notes);
