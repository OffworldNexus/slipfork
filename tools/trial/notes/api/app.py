from fastapi import FastAPI

# the ASGI app that uvicorn serves as app:api
api = FastAPI()


# GET / returns JSON, so the world has an answer to check
@api.get("/")
def index():
    return {"app": "notes"}
