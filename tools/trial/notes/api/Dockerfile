# the Python runtime for the API, from the image you already know
FROM python:3.14-slim

# uv installs the dependencies and runs the app inside the world
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/

# your live checkout is mounted here
WORKDIR /project
