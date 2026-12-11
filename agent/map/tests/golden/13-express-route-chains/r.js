const router = express.Router();
router.route('/users')
  .get(list)
  .post(create);
router
  .route('/users/:id')
  .delete(remove);
v1Router.put('/v1/x', h);
