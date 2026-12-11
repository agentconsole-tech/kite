from fastapi import APIRouter
import psycopg
router = APIRouter()

@router.get("/a")
def a(): ...

@router.patch(
    "/a/{id}",
)
def b(): ...
