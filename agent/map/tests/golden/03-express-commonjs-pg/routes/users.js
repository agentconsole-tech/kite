const router = require('express').Router();
router.get('/', list);
router.post(
  '/',
  create,
);
module.exports = router;
