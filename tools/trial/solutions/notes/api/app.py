import os

import psycopg
from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()


# GET / returns JSON, so the world has an answer to check
@api.get("/")
def index():
    return {"app": "notes"}


# /api/db runs a query on PostgreSQL through DATABASE_URL, which Slipfork injects
@api.get("/api/db")
def db():
    with psycopg.connect(os.environ["DATABASE_URL"]) as conn:
        row = conn.execute("select version()").fetchone()

    return {"version": row[0]}


# GET /api/ping answers with a fixed JSON body
@api.get("/api/ping")
def ping():
    return {"pong": True}
