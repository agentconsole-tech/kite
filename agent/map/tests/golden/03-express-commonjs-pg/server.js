const express = require('express');
const cors = require('cors');
const users = require('./routes/users');
const { requireAuth } = require('./auth');
const app = express();
app.use(cors({ origin: 'https://app.example.com' }));
app.use('/api/users', requireAuth, users);
app.get('/healthz', (req, res) => res.send('ok'));
app.listen(3000);
