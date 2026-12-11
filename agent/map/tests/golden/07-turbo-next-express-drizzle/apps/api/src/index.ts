import express from 'express';
import Stripe from 'stripe';
const app = express();
app.use(authenticate);
app.post('/charge', h);
