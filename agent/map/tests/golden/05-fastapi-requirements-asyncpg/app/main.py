from fastapi import FastAPI, Depends
from .auth import get_current_user
import asyncpg

app = FastAPI()

@app.get('/items')
async def items(): ...

@app.post('/items')
async def create(user=Depends(get_current_user)): ...
