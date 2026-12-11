import Stripe from 'stripe';
const stripe = new Stripe(process.env.KEY);
app.post('/webhook', (req, res) => {
  const e = stripe.webhooks.constructEvent(req.body, req.headers['stripe-signature'], secret);
});
