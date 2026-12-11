from fastapi import FastAPI, APIRouter, Depends
import stripe as stripe_sdk
from redis.asyncio import Redis

router = APIRouter(dependencies=[Depends(verify_token)])

@router.post('/charge')
async def charge(): ...
